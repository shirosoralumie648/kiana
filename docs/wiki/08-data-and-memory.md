# 数据、会话与记忆

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 配置、认证、会话历史、Work 状态、记忆数据、迁移与恢复边界 |
| 负责维护者 | `kiana-session-core`、`kiana-session`、`kiana-core`、`kiana-config`、`kiana-memory` 模块维护者 |
| 最后核对 | 2026-12-24，核对个人提醒文字更新、个人 Work 团队入口和相关边界、上下文压缩、输出存档、请求编译与记忆召回 |
| 权威性 | 存储格式版本、迁移和唯一标识以类型与读写实现为准；本页说明数据所有权 |

## Personal PM 私有档案与兼容性

`personal-workspace` 是管理会话目录。`personal-pm/profile.json` 保存本地身份和偏好，`personal-facts.json` 保存用户显式写入的主题事实，`portfolio.json` 保存项目绑定摘要、派工和最小回执。这些文件含用户数据，不能提交到项目或作为设备同步包直接复制。文件权限和原子写入由 [personal_home](../../crates/kiana-session/src/personal_home.rs) 及子模块控制。

`personal-pm/personal-agenda.json` 保存[个人安排](../../crates/kiana-session/src/personal_home/agenda.rs)。每份本机档案独立，日期采用主机本地日历。用户通过终端或显式授权的网页增改事项。文件最多 128 条，编号随版本增长，移除后不复用。已完成记录不参与模型检索。查看和编辑不产生模型请求。清单没有日历同步。显式设置的本机提醒将保存提醒版本、当地时间、触发时刻与认领状态。终端工作台认领后不会重复弹出，提醒信息不进入模型的待办摘要。

个人容量资料保存在独立的 `personal-agenda-capacity.json` v1，原待办 v1/v2 不改变；旧程序不会读取此文件，也不能展示容量检查。用户可问“这周还能接一件事吗”或“我的待办 容量”，管家收到只读的本机计算结果。通过 `:work agenda capacity show` 查看待办和容量版本，然后用 `estimate <容量版本> <待办版本> <编号> <分钟> <带时区、秒为 00 的固定长度 RFC3339 截止> split|continuous|machine` 填写估时，用 `window <容量版本> <带时区的 RFC3339 起始> <结束>` 添加空档，`windows-clear <容量版本>` 清除空档后可重填，`clear <容量版本>` 清除全部容量资料。每次写入要求当前版本；事项正文或日期变更后旧估时不再用于计算，须重新确认。

检查仅计未完成且明确提供的本人任务；机器任务独立列出。合并重叠空档，按各截止时刻累计已知需求和之前的空档，显示最大累计缺口。缺失信息、连续任务和机器可用性均不作完成保证；计算不改期、不派工、不发送消息。旧程序或其他版本修改待办后需重新检查，旧程序不能识别容量资料。

个人安排 v3 在同一份原子写入的本机文件中保存用户创建的人物、稳定编号、区分提示与别名，以及待办的可选人物编号。旧 v1/v2 可读取，人物操作首次成功时升级；旧纯文字事项不自动关联。旧程序不能读取 v3，升级前应保留备份，不应与旧版交替写入。重复检查区分人物编号；两项不同人物的同日同文可并存，未关联事项仍按原规则防重。人物匹配只有用户主动查询时进行，重名列出候选供选择；不会自动猜测或发送消息。指定人物问答只发送匹配结果及该人物的最多八项未完成事项，重名时只列匹配候选。独立提醒保留事项编号，不额外把人物姓名加入原横幅。

个人安排 v4 在同一私有原子文件中记录重复系列、单一当前待办及每次完成或跳过历史；v1–v3 旧事项不自动重复。固定每七天基于计划日期推进；完成后七天按用户选择的固定 UTC 偏移中的完成日期推进。固定偏移不跟随夏令时变更。完成、跳过和改期撤销旧提醒，撤销完成不恢复它；改期、跳过及撤销先显示预览并使用版本确认，后继有改动时拒绝覆盖。网页勾选使用已有的待办版本保护；终端完成需提供当前系列版本。旧程序无法读取 v4，升级前保留备份，不能与旧版交替写入。历史达到 128 次时拒绝继续追加并保留记录。

个人提醒认领后仍按事项编号核对当前记录；显示层读取当前文字，不把认领时复制的文字当成最新内容。改期、完成、删除或关闭提醒仍使旧认领失效。

`personal-pm/teams.json` 支持 v1 和 v2，保存[团队定义、流程、对话、触发记录、每次任务和产物版本](16-work-teams.md)。内容包含角色资料、人工修改稿和显式沿用的副本。旧任务使用启动时保存的成员配置。删除当前成员资料不会清除历史任务里的配置快照。首次成功排入 `staff` 请求才升到 v2，用 `planning` 标明新团队、选定工作包或任务步骤简报。补充要求通过 `refines` 记录所选上轮的编号。原消息删除后，已生成的后续答复仍保留，无法再通过旧编号补充。取消或清空请求后不会降级。手动建组沿用现有流程结构，分工列表和在手数量按任务现场计算。删除任务时清除与该任务关联的简报。记录采用专用锁和私有原子写入。所有者视图隐藏历史配置副本、绑定摘要和对话选择键。模板另做权限剥离，来访授权仅留在当前监听器内存。

项目组合的版本变化如下。

| 本地格式 | 新增内容 | 兼容行为 |
| --- | --- | --- |
| v1 | 登记、派工、Work 关联和基础回执 | 不补造未知的版本、规划或检查信息 |
| v2 | 可选的 `receipt.progress` 与 `after` | 每项最多八个不同的前置编号，排序后保存，必须指向更早的本地记录。仍被引用的前置记录不会被容量淘汰 |
| v3 | 按别名存放 `charters`，每份章程带独立项目编号与修订，派工保存当时的编号和修订 | 加载时根据目录、章程与上游状态计算 `outdated`，保留原派工内容和验收。变更不会反写旧任务 |
| v4 | 保存 `consumed_offers`，记录本机已经接收的提议编号 | 只保留编号，不保存已移出委托的正文。接收编号与委托一起写入，入队失败不消耗编号。升级时保留仍在清单内的全部编号，无法追溯升级前已移出的记录 |
| v5 | 已验收的委托可以附带 `siteCheck`，记录 `observedAtMs` 和 `same`、`changed` 或 `unknown` | 旧数据缺失表示还没有现场核对。与验收回执分开存储。再次接单、项目解绑或相关章程失效时清除，不向账号时间线共享 |
| v6 | 团队工单增加 `assignment`，保存任务、步骤、尝试、成员和工具范围 | 尚无派工活动记录时从 v5 升至 v6，后续写入不会降级 |
| v7 | 按工单编号保存 `activity`，含可选原工单、接单请求、开始时间、状态汇报和已读标记。新回执可有 `progress.operations` | 首次有活动记录时写入。每个编号与结论只保留一条汇报。旧终态按原更新时间投影，不推断开始时间和工具结果 |

读取 v1 到 v6 文件时按需要在内存转换，下一次持锁修改成功时才整份原子写回。其他版本、档案不符或结构损坏会拒绝加载。旧客户端无法读取新增的 v7 字段，回退前应保留升级前副本并停止并发写入，不能只调低版本号。Work 账本与 SDK 版本未随之变更。上限为 64 个项目、256 个委派和 4 MiB 本地文件。见[读写实现](../../crates/kiana-session/src/personal_home/portfolio.rs)及[章程](../../crates/kiana-session/src/personal_home/portfolio/charter.rs)。

用过个人事实的派工草稿只在当前会话内存中保留五分钟，确认编号不从历史重建。核对和确认时重查会话、最近答复、匹配事实、项目绑定、章程和依赖。原始模型输入和工具调用仍受会话保留规则约束。参见[草稿实现](../../crates/kiana-session/src/agent_session/personal_pm/brief.rs)。

旧版工作台通过兼容服务的 `/api/v1/timeline/events` 发送首页文本事件。仓库内的 `cloud/` 账号 PM 使用独立协议，详见[工作台跨设备交接](user/agent-and-work.md#工作台跨设备交接)。`KIANA-DESK-OFFER/1` 和 `KIANA-DESK-PROFILE/1` 分别封装定向提议和可选偏好。新版在注入模型前排除协议消息，旧端可能把它们当普通文字。确认编号绑定消息内容，不能作为设备认证。个人事实和项目章程不会作为偏好共享。

同目录的 `project-paths.json` v1 保存档案标识和别名对应的本机绝对路径。只在用户执行 `work link` 或 `work unlink` 时持项目组合锁更新，采用私有权限和原子写入。路径不会写入委托、浏览器、模型上下文或账号频道。旧登记可重新 `link`。索引缺失、目录被替换或绑定不符时，终端不得据此启动执行。网页只使用本次显式授权的目录。备份时按敏感本机数据处理。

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

会话格式 v4 为新用量记录提供可选缓存读取证据。v3 升级时先备份，仅升级 header，不推断历史读取量；只读打开不改磁盘。旧客户端可能不保留新证据，回退使用升级前备份。 Usage 与 session_stats 可携带证据；headless 的 result 和 usage_update 使用独立的差分结构，不提供此证据。

会话数据是跨版本用户数据。新增记录字段时检查默认值、旧记录读取、未知记录类型、序列化顺序、数值语义和部分损坏处理。改变解释方式时增加带版本的迁移，并保持旧会话可诊断。

上下文变更说明使用带版本的隐藏自定义消息记录，重放到模型时保留原用户消息内容与顺序；终端、分叉列表和分享导出不把它当用户输入。旧版未标记的记录来源无法确定时保留显示，避免隐藏真正的用户输入。HTML 导出仅保留隐藏记录的树结构，不包含其正文；完整文本导出仍包含用于恢复的原始记录。

会话里的提示词前缀快照保存为自定义记录 `kiana.prompt.snapshot`（`schemaVersion: 1`，`revision` 递增）；没有这条记录的旧会话照常编译一次并补写。Agent 会话的用户要求清单保存为自定义记录 `kiana.requirement`（`schemaVersion: 1`，`source` 为 `user`、`scheduled` 或 `system`，`text` 为原文，更正条目另带 `corrects` 指向旧条目 id）。记录只追加，不删除旧条目，也不新增会话条目类型或版本迁移；普通消息投影不包含这些记录，只在压缩后和更正位置把清单快照加入请求。定时任务和系统轮次与用户要求分开标记，实现入口为 [`requirements.rs`](../../crates/kiana-session/src/requirements.rs)。

会话管理器在进程内缓存当前分支的只读投影，任何写入（追加、替换、分支、重置、切换会话）都会使缓存失效；请求构造、压缩检查和提示词快照共享这份 `Arc` 投影。缓存不改变会话文件格式和已有记录。

### 同名会话与跨项目恢复

列表和继续最近会话使用相同的摘要活动时间：先取消息活动时间，再取会话头时间，最后取文件时间；无效时间排最后，同时间按路径倒序。列表与继续均跳过无法读取的摘要；继续和恢复选择器保留扫描时文件身份和头尾摘要，所选文件消失、清空、文件身份或已扫描窗口发生变化时报告错误并要求重新选择。长会话列表只检查头尾窗口，不承诺发现同一文件中段原位改写且修改时间被恢复的情况；打开后对所选文件计算完整前缀摘要。只读跟随接手前核验文件身份和已读取前缀，同一文件的追加可继续接手。大文件仍只扫描摘要窗口；打开旧会话继续走现有迁移和租约流程。

以同一用户的两个项目 `a-b` 和 `a/b` 为例，默认目录编码会把路径分隔符转换成连字符。项目可能映射到相同目录。项目内的[列表和精确查找](../../crates/kiana-session-core/src/session_manager/manager/listing.rs)以及[继续最近会话](../../crates/kiana-session-core/src/session_manager/manager/construction.rs)还要核对头部的 `cwd`。显式文件路径和跨项目分叉另走 [CLI 会话选择](../../crates/kiana-coding-agent/src/app/session_selection.rs)。

两个项目都能把新会话命名为 `daily`。[会话头](../../crates/kiana-session-core/src/session_manager/stored_entry.rs)另存 `workStorageId`，[运行时与离线查询](../../crates/kiana-session/src/continuity.rs)通过 `work_root_for_header` 把它映射到工作根下的 `instances/<摘要>`。即使还没有对话，`persist_work_owner` 也可先写入会话头。重开时应核对该身份是否保留。

缺少实例字段的历史会话继续读原布局。[启动检查](../../crates/kiana-coding-agent/src/app/session_runtime/legacy_work.rs)发现归属冲突或无法查明归属时，通过会话层覆盖关闭 Work 和验收，保留其他连续性设置。[离线查询](../../crates/kiana-coding-agent/src/work_cli.rs)针对存在歧义的单项报错，聚合查询将其列入 `skipped` 并标记 `ambiguous_legacy_owner`。排查时先保留原会话头和账本，不要仅凭相同名称合并记录。

## 上下文压缩与工具输出存档

会话层在每轮结束时检查模型窗口和当前压缩边界。达到配置的触发线时，`kiana-session::agent_session::compaction` 使用 `kiana-session-core::compaction` 生成摘要并保留最近消息。发送前的窗口预检发现输入将超限时，会先按同一作用域运行压缩，再用新的投影重建请求。若关闭自动压缩或重建后仍然超限，预检返回窗口错误。发送前还会用同一套估算和 4096 token 输出安全余量计算剩余回答空间：低于最低值（窗口的八分之一，最高 4096 token；模型自身 `max_tokens` 更小时以模型为准）时同样先按作用域压缩。压缩后仍不足或自动压缩关闭时不发送只能输出极少 token 的请求，而是返回包含窗口、输入、系统提示词、工具说明、历史消息、安全余量、剩余空间、最低值和差额的说明，并建议减少启用的工具（精简模式）、换更大窗口的模型或新开会话；系统提示词与工具说明合计超过窗口一半时优先提示精简工具。实现入口为 [`answer_room.rs`](../../crates/kiana-session-core/src/compaction/answer_room.rs) 和 [`request.rs`](../../crates/kiana-session/src/agent_session/request.rs)。工具调用链中的未完成调用不会被轮末压缩切开。

压缩参数由 `compaction.enabled`、`compaction.trigger`、`reserveTokens`、`keepRecentTokens` 和精确的 provider/model 覆盖共同决定。已知窗口时，默认在 80% 触发，最高为 90%，隐式近期保留量为窗口的四分之一且最多 20,000 token。近期消息选择和 Work checkpoint 都按当前可见作用域计算。压缩触发检查复用请求构造时已解析的作用域投影，不在同一轮重复解析。本地估算分别计量字符宽度与图片，并在有可用的上游 usage 时校准。请求前缀摘要按消息前缀增量缓存，只序列化新增消息，与整份重算逐字节一致。压缩会在会话里留下边界和摘要记录，UI 通过 `/compact`、`/autocompact` 和 `/context` 显示状态，细节见[会话、分支与恢复](user/sessions.md#上下文压缩)。

有持久会话存储的 Agent 在工具结果第一次进入历史前应用 `tools.outputTokenLimit`。超过默认 8,000 个估算 token 的文本会保留开头和结尾预览、行数及 `artifact://` 引用，完整内容写入当前会话的 artifact store。`read` 以该引用和从第 1 行开始的行号区间分页取回，取回内容作为新的工具结果追加，原先的工具结果不改写。引用绑定会话、当前 Work 和执行者范围，PM 或替换了 `read` 工具的运行时不会自动获得 Agent 存档读取器。界面展开只在本机显示当前页，`/context` 汇总归档数量与估算大小。这两种查看都不会把原文附加到模型请求。

实现入口为 [`output_archive.rs`](../../crates/kiana-session/src/agent_session/output_archive.rs)、[`archive.rs`](../../crates/kiana-tools/src/definition/archive.rs) 和 [`read.rs`](../../crates/kiana-tools/src/read.rs)。存档前按已知密钥格式脱敏，临时会话或存储不可用时不产生可取回的持久引用。该保护限制历史增长，并不替代工具自身的输出上限或人工核对。

## Work 请求编译与缓存报告

PM、Project PM、Worker 和 Reviewer 的请求在会话边界经过 `request_compile`。`work.context.compiler` 可设为 `off`、`shadow` 或 `on`，默认 `shadow`。`shadow` 生成作用域、预算、工具遮蔽和前缀摘要的对照结果，但发送原请求。`on` 发送经过校验的编译结果，编译失败、Work/Run/权限/版本绑定变化或最终摘要不一致时拒绝发送。普通 Agent 请求不因该设置自动变成 Work 编译请求。

编译器分别计算共享前缀和含冻结目标、约束的 Work 前缀摘要，并记录策略、估算 token、遮蔽数量和上游 usage 中的缓存命中及未命中 token。编译器复用会话投影和增量前缀摘要，不重复序列化已有消息。成功收到 usage 的非内部请求可将报告写为 `kiana.work.compile`，其中不含完整请求正文。Host 的 [`compile.report`](reference/control-protocol-v3.md) 只返回当前会话分支内 Work 与 Run 匹配的报告。未收到 usage、未成功持久化或请求超出编译范围时，可能查不到报告。

`/status` 显示本会话累计缓存命中率、Kiana 自身耗时（首次、最新、最大）和空闲 CPU，`/usage` 显示输入、输出、缓存读取和缓存写入，`/context` 显示下一次请求估算、归档数量和最近一次请求的缓存读取量。`/context all` 可查看详细分段及其来源。缓存命中数字来自上游 usage。自身耗时只统计非内部模型请求，空闲 CPU 在界面至少空闲 1 秒后采样，样本不足或平台不支持时显示暂无数据。实现参见 [`request_compile/report.rs`](../../crates/kiana-session/src/agent_session/request_compile/report.rs)、[`inspector.rs`](../../crates/kiana-coding-agent/src/agent_tui/inspector.rs) 和 [Work 上下文编译决定](decisions/ADR-W03.md)。

## Work 数据

Work 使用稳定的 Work UID 与可读 ID 区分所属对象。每个运行保留自己的状态和尝试、审批及证据关联。Run 序号、request identity、worktree/environment、状态与检查点不能只存在于聊天文本里。

查询/恢复路径只展示已保存事实。无法确定进程崩溃前某个工具是否执行时，保持不确定并查证，不能凭“没有结果事件”补造失败或成功。

[执行者答复](../../crates/kiana-session/src/personal_home/portfolio/execution/reply.rs)保存在项目会话的自定义记录 `kiana.work.handoff_reply.v1`，限于已验收的委托。仅保留最后正常结束的可见文本，去除终端控制序列并限制在 8192 字节内。它可能包含项目内容和敏感数据。原始会话的备份、文件复制或原样导出可能包含这份记录。删除网页显示不会删除项目记录。自动项目回执、个人记忆和账号回报不带这份文本。

项目检查候选批准后的记忆正文在 `Summary reference:` 和 `Source references:` 之后可附带 `Work context:`，记录规范化逻辑工作目录和验收时的 `workspace revision`。进入具体 Work 时，只引用与当前验收条件中的 `tests_passed:` 命令、逻辑工作目录和验收版本严格匹配的已审核检查，按当前验收条件顺序去重、最多六条；没有匹配或纯人工审阅时不注入。PM Home 沿用旧的六条项目级规则，旧格式正文没有工作上下文，只对 Home 生效。

详细状态机见[Work 与 PM 生命周期](06-work-pm-lifecycle.md)。

## 配置和 secret

用户设置、项目设置、命令行覆盖与 session 级临时值来自不同信任层。读到最终值时还要保留来源，避免不可信项目参数控制凭据加载或子进程环境。

凭据独立于模型元数据管理。模型 ID、能力和端点配置不应要求把 key 写入 `models.json`。持久凭据应经 Kiana 凭据存储路径读写。使用临时运行目录或 `--ephemeral` 路径时核实其配置、会话和 secret 是否符合零落盘语义。

## 记忆边界

`kiana-memory` 管理跨会话的 `user` 和 `project` 记忆。项目记忆按项目和信任状态加载，默认存于 `<项目>/.kiana/memory`，个人记忆默认存于 `~/.kiana/memory`。两者分别保存主题、索引和审计。项目检查候选批准后在正文来源引用之后记录 `Work context:`（逻辑工作目录与验收版本），具体 Work 按当前验收命令、逻辑工作目录和验收版本复用；详见[记忆作用域与文件](user/memory.md#作用域与文件)。

本轮自动召回返回记忆，或模型调用 `memory` 工具的 `list` 时，会记为读过个人/项目记忆。同一任务随后联网或写外部服务前需要再确认一次，且这次确认不能持久记住；仅读取记忆索引、摘要计数或记忆名称不算读过正文。子代理与父会话共享这份标记，详见[安全与协议边界](07-safety-and-protocol.md#私人内容保护)。

### 本轮预览与范围

在启用记忆的受信项目中，空闲 Agent 可用 `/memory preview start <消息>` 查看候选。用 `/memory preview add <编号>`、`remove <编号>`、`summary on/off` 或 `clear` 调整选择，再用 `/memory preview send` 确认这一条纯文本消息。预览只在本机计算，不调用模型。发送前会重新核对消息、会话分支、选中的摘要和条目版本，变化时要求重新预览。选择只影响本轮新附加的参考资料，已有的会话内容仍保留。预览会分别说明本轮手动关闭摘要、尚未生成总览、引用过期或范围偏好导致的暂停附加；没有发送回执前不显示已发送。

`/memory scope` 可给已确认的偏好设置 `scene`、`topic`、`audience` 和 `goal` 条件。候选按本轮明确标记的交付物匹配，条件不齐或不符时跳过该项。多项交付中，匹配的偏好只用于相应部分。含有范围偏好的存储区会暂停附加普通摘要，避免摘要把偏好带入其他任务。`/memory overview` 与 `kiana memory overview --json` 分开报告「总览是否收录」和「当前能否附加」：核对条目仍只列编号与覆盖状态，新增的 `summary_attached` 和 `summary_attachment` 说明能否附加及原因。清除最后一项范围限制并重建总览后恢复附加。命令和示例见[本轮记忆预览](user/memory.md#本轮记忆预览)与[明确的偏好范围](user/memory.md#明确的偏好范围)。

### 停用与来源失效

普通召回扫描到明确处于有效期外或已被替代的条目时，在现有读取预算内继续寻找候选；这些条目仍计入读取次数，保留来源和别名核验所需的头部信息。读取预算耗尽时报告截断。扫描后文件修改时间变化或无法核对时，本轮保守跳过并报告变化，下一轮重新扫描；附加正文前仍复验文件。

`/memory withhold` 暂停选定条目进入后续召回，原正文和来源仍可查看。修改来源正文时，写入批次沿 `derived_from` 标记直接和间接的派生条目待复核，并让旧摘要失效。此时普通召回可显示复核提示，无可用的派生正文可附加。记忆预览会排除待复核条目。核对当前内容和出处后，使用 `/memory revalidate` 恢复对应条目的有效性。预览和召回会重查文件状态及来源，已发送内容和历史记录按各自保留规则处理。

整理重复条目时，只有类型和正文相同、且 `preference_scope` 与 `derived_from` 也一致的条目才会合并。受众范围不同（包括无范围与限定受众）的偏好、来自不同合同或不同来源组合的结论各自保留，不会被归档成另一条。

合并时，保留条目的 frontmatter 会记下被归档条目的旧名、来源 id 和合并后的来源版本（`aliases`）。召回每次从 manifest 全量条目核对别名：来源须同层、仍存在、名称与版本匹配且 `superseded_by` 指向保留项，且任一作用域没有其他活跃条目占用该旧名。停用、遗忘、撤销合并或来源改名后旧名不再生效；保留项改成旧名时按当前名命中且不再标为旧名命中，改成其他名时别名仍随保留项有效。旧名只参与匹配，不额外占正文位置或 token 预算。

相关实现见 [`memory_wiring/preview.rs`](../../crates/kiana-session/src/memory_wiring/preview.rs)、[`recall.rs`](../../crates/kiana-memory/src/recall.rs)、[`invalidation.rs`](../../crates/kiana-memory/src/store/write_batch/invalidation.rs)。

## 统一原子写入

覆盖写入本地状态、会话和执行记录时使用 [`kiana_core::atomic_file`](../../crates/kiana-core/src/atomic_file.rs)：在目标同目录创建临时文件并写入，设置最终权限后对文件调用 `sync_all`，再原子替换目标并同步父目录。替换前会再次检查目标，拒绝符号链接目标、非常规目标和符号链接父目录；临时文件在失败返回时清理，不删除其他进程留下的临时文件。父目录同步失败会返回错误，但此时新内容已经可见。`kiana-config` 保留原来的重导出，旧调用方行为不变。

权限策略分 `Private`（新旧均 `0600`）、`ProjectShared`（保留已有权限，新建 `0644`）、`PreserveOrPrivate`（保留已有权限，新建 `0600`），以及恢复、回滚和撤销使用的 `WritePolicy`（按指定权限新建或精确设置）。checkpoint 恢复对已有文件保留原权限和可执行位，新文件按 git 权限位创建（`100755` 为 `0755`，其余 `0644`）；回滚使用备份权限；撤销使用恢复前的权限位（`& 0o777`）。测试可经 `write_atomic_with` 或 `replace_atomic_with` 注入落盘失败，确认原文件字节不变且不留下 `.tmp.` 文件。

以下写入有意不走该实现：

- [`kiana-tools/src/atomic_write.rs`](../../crates/kiana-tools/src/atomic_write.rs)：异步写入、no-clobber 语义和自定义错误码。
- [`kiana-server/src/daemon/ide/files.rs`](../../crates/kiana-server/src/daemon/ide/files.rs)：需要 ETag、显式权限和专用错误。
- [`kiana-memory/src/store/persistence.rs`](../../crates/kiana-memory/src/store/persistence.rs)、[`kiana-ai/src/cli.rs`](../../crates/kiana-ai/src/cli.rs)、[`kiana-codemode/src/wasm/disk_cache.rs`](../../crates/kiana-codemode/src/wasm/disk_cache.rs)：所在 crate 不依赖 `kiana-core`，补依赖需要改依赖方向。
- no-clobber、流式写入、目录创建、自更新替换、日志轮转和远程对象存储不是同目录普通文件覆盖写。

验收覆盖 `kiana-core/tests/atomic_file.rs`（权限策略、符号链接和非常规目标拒绝、失败注入与临时文件清理）、`checkpoint/tests/undo.rs`（恢复、回滚、撤销的落盘失败注入，可执行位与权限保留，1,000 个文件恢复与旧 `fs::write` + `fs::rename` 的计时对比；计时只打印不设阈值），以及 `checkpoint/metadata.rs`、`checkpoint/ledger.rs`、`execution.rs`、`package_manager_cli.rs` 内的失败注入测试。1,000 个文件的改前/改后耗时需在目标机器运行测试查看。

## 迁移和恢复清单

- [ ] 新数据包含可识别 schema/version，旧版仍可读取或迁移失败可诊断。
- [ ] 写入是原子或有补偿/检查点，磁盘满、权限错误和崩溃不会留下伪成功状态。
- [ ] 重试不会重复已提交的非幂等副作用。
- [ ] 账本记录和执行结果互相绑定，旧证据在文件/版本变化后失效。
- [ ] 对不同用户、项目、设备和会话的可见范围有测试与恢复核对。
- [ ] 凭据和隐私数据不会进入 telemetry、普通日志、外部客户端历史 或 Wiki。

迁移预演/切换/回滚里的目录枚举、备份读写与 fsync、临时目录创建和槽位发布都在阻塞线程池里执行，回滚失败清理不接取消；worktree ownership 记录的读写与锁也在阻塞线程池，单次小 `metadata`（如刚创建的补丁文件）留在主线程并注明原因。未覆盖的同步 `read_dir` 公开入口（如 `SessionManager::find_by_id`）已注明调用方需要放进 `spawn_blocking`。

记忆条目合并后写入的 `aliases` 是 v2 可选元数据；当前版本读取旧条目时字节不变。旧版本遇到未知的 `aliases` 字段会拒绝解析该文件，旧版本读取新库前需先升级。

### 待办提醒的本机回放

`personal_home::agenda::tests` 用受控时钟核对了跨日更正和只改标题，两次有效提醒都在指定分钟被认领。完成后重开、改日期、删除和关闭提醒四项均没有误发，改时间前的旧通知也没有出现。两个轮询器在重启后同时读取档案，迟五分钟的一项被认领，迟六分钟的一项标为错过。重复轮询和时钟回拨产生的重复认领数为零。这些数字只说明档案认领行为，不能保证用户实际看到通知。
