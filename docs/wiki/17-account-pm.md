# 同一个 Personal PM 如何指挥多台设备

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 账号管家、执行者、设备选择、回执和通知 |
| 负责维护者 | PM 核心、账号服务、宿主和终端维护者 |
| 最后核对 | 2026-12-27 |
| 权威性 | 协议以 Rust 类型和端到端测试为准，页面描述当前实现 |

[从双机示例开始](user/account-pm.md) · [设计选择](decisions/ADR-020-ACCOUNT-PM.md) · [本机工作台](15-personal-pm-and-work-architecture.md)

云端临时执行环境目前仅有提议设计稿（默认关闭、未批准实装、未实装），不改变本页描述的当前实现（见 [ADR-023 设计稿](decisions/ADR-023-CLOUD-EPHEMERAL-EXECUTION.md)，关联 #187，最后核对：2026-12-26）。

## 部署与所有权

```mermaid
flowchart TD
  terminal["终端或桌面中的 Work"] -->|pm.location = cloud| cloud["云端 PM · 每个账号一个对象"]
  web["手机或电脑浏览器 /pm"] -->|同源会话| cloud
  terminal -->|自托管地址和单次授权| host["kiana host pm · 账号文件"]
  terminal -->|默认 local| local["本机工作台和项目组合"]
  cloud --> core["kiana-pm-core · 对话、选设备、验收"]
  host --> core
  core -->|交给部署端发送| relay["账号中继"]
  relay <-->|出站 WebSocket| A["工作机 A · 已登记项目"]
  relay <-->|出站 WebSocket| B["工作机 B · 已登记项目"]
  A --> take["本机工单、Project PM、执行者与独立验收"]
  B --> take
  local --> take
```

- **账号**拥有远程对话、派工、偏好和审批状态。客户端通过 `GET /api/pm` 读取快照，通过 `POST /api/pm` 提交带唯一编号的动作。快照包含 `revision`、`preferences`、`conversation`、`tickets`、`devices` 和 `tools`。接口定义见 [Request 和 Action](../../crates/kiana-pm-core/src/lib.rs)。
- **设备**拥有允许目录、项目绑定、模型、凭据、实际权限和项目证据。手机和笔记本使用项目别名。设备出站连接中继，无需为项目目录开放公网入站端口。
- **客户端**拥有当前标签、草稿、滚动位置和正在核对的卡片。换设备后从账号读回最近的对话和工单。本机个人档案、项目会话和未提交草稿不会被整份上传。
- **执行者**只接受与设备身份和登记项目绑定、在权限上限以内的任务。普通 `kiana connect` 不承担项目执行。可用[执行者控制命令](user/daemon.md#在另一台电脑上接单)查看状态、暂停和恢复。

## 一次请求

1. [终端入口](../../crates/kiana-coding-agent/src/pm_remote/mod.rs)从用户设置读取 `pm.location`。项目级设置不能改写管家目的地址。账号服务使用绑定来源的设备凭据，浏览器使用同源会话。自托管地址只收到针对目标设备、HTTP 方法和正文摘要绑定的 30 秒一次性凭证。
2. [对话与派工](../../crates/kiana-pm-core/src/conversation.rs)处理进度、项目查询和明确指定的任务。可选的[规划器](../../crates/kiana-pm-core/src/advice.rs)取最多八条近期消息、六项工单摘要和 48 项在线项目登记信息，包括用户填写的简介。它可以回复、建议验收条件，或用[共用工单提案](../../crates/kiana-pm-core/src/brief.rs)将一个目标拆成最多八项独立任务。推理在写锁之外完成。账本版本变化后拒绝过时建议。
3. [选设备](../../crates/kiana-pm-core/src/routing.rs)先核对用户指定的设备，再检查项目归属、在线状态和读写、执行、联网能力。未获得唯一匹配时保留 `queued`，设置 `attention` 和可选的 `choices`。[提案路由](../../crates/kiana-pm-core/src/planner.rs)记录拒绝设备建议的原因。模型提案默认等待带 `confirmed` 的 `choose` 动作，确认时按当前登记重新过滤。仅账号设置 `autoRead` 允许直接派出匹配的只读提案。
4. [存储接口](../../crates/kiana-pm-core/src/store.rs)以单个版本写入对话、偏好和工单。云端由 [Account 对象](../../cloud/src/service/relay/pm.rs)串行处理，自托管由[本机宿主](../../crates/kiana-server/src/personal_pm/mod.rs)和[独占文件锁](../../crates/kiana-session/src/personal_home/account.rs)保证单写者。最近 128 个请求编号用于去重。跨进程断线后先读工单，避免使用新编号重复提交。
5. [中继](../../cloud/src/route.rs)将 `taskId`、发起者、接收者和有效期绑定。设备通过 [Work 消息](../../crates/kiana-protocol/src/mesh_sync/relay/work.rs)回报项目工单号及审批。每个审批决定绑定到请求号。允许操作需要二次确认，过期或已经处理的决定失效。拒绝要带 1–512 字节的理由，不能含控制字符。网页端对写入、执行和联网的批准还要在本机做一次通行密钥（指纹、面容或设备密码）确认，可在设置里选免重复验证的时长；这只是本机确认门，服务端尚未做 WebAuthn 身份绑定。
6. [执行者](../../crates/kiana-coding-agent/src/executor/tickets.rs)以项目为单位核对目录、信任和额度。只有当项目实际验收通过且回执有效时，管家才记录 `accepted`。检查无法判定时为 `needs_review`。连接层的成功和模型的总结都不足以通过验收。

## 人工验收与返工

- `needs_review` 工单可由用户人工处理：`Action::Review` 带 `decision`（`accept` 或 `rework`）、可选的返工要求 `reason` 和确认标记 `confirmed`。云端由[账号对象](../../cloud/src/service/relay/pm.rs)从已认证账号和请求头 `X-Kiana-Device` 记录操作人、来源（`device`/`browser`）和设备；自托管记录服务器设备。决定和人工验收记录写入工单并追加到[时间线](../../cloud/src/service/relay/pm_history/timeline.rs)的 `manual_review` 事件。
- 人工通过进入 `accepted_manual`（已验收（人工）），与自动通过的 `accepted` 区分；保留原回执和原因类别供审计。执行设备离线或已撤销时仍可人工通过，`manualReview.executorChecked` 为 `false`，并注明“执行结果未在设备上复查”。
- 人工退回把原单标为 `reworked`，原单的目标、验收条件、回执和记录不改写；[人工验收状态机](../../crates/kiana-pm-core/src/review.rs)生成子单 `pm-{请求编号}-0`，通过 `reworkOf` 关联原单，派回原设备（原设备未知时回到设备选择），并把原单回执和用户这句话按 [Work 返工交接](user/work-rework-handoff.md)的 `rework-handoff` 格式附在子单目标后。
- 人工退回的理由按 Unicode 字符计数，最多 512 个字符；子单目标仍受 4096 字节上限约束。
- 同一工单并发验收由账本单写者和 `needs_review` 且尚未人工处理的检查串行判定：先到的生效，后到的返回冲突，云端映射为 HTTP 409 `pm_state_changed`，网页和终端提示“该工单已处理或状态已变化”。网页提交同时带 `X-Kiana-Pm-Revision`，版本落后同样返回 409。
- 已知限制：`kiana-pm-core` 不依赖会话层的秘密脱敏，交接和回执内容只去控制字符并按预算截断，不保证剔除用户写进目标或回执里的敏感文本；执行设备离线或撤销时退回生成的子单可能直接进入派工失败（`dispatch_unavailable`）。

## 进度、失效与隐私

| 现象 | 控制点和恢复方法 |
| --- | --- |
| 设备离线或多个候选 | 进入“需要你”。设备恢复后选择当前在线的目标。不会静默改派给其他设备。 |
| 客户端丢失响应 | 先刷新快照。重复编号在去重窗口内返回已有状态。设备用持久化派工记录补报未确认的回执。网络交付没有跨机器原子性。 |
| 审批在另一端处理 | 刷新后关闭失效卡片。来自旧卡片的请求不能给新操作授权。 |
| 工单过期 | 云端用 Durable Object alarm，自托管用本机时钟，读写时也会检查。超时工单进入复核，晚到结果不会改写终态。 |
| 网页离线 | 已登录网页的只读 WebSocket 仅提示刷新。每次数据请求重新鉴权。连接不可用时可见页面短轮询。重新连接时以最新快照为准。 |
| 手机通知 | 启用后登记为常用设备，与登录会话分开，登录过期后仍可接收。推送服务只接收无正文的唤醒。Service Worker 凭同源会话或设备令牌读取最新事件类别，不包含项目名、命令和代码。点通知直达对应工单处理页，已处理时显示结果并尽量自动收起。可按类别、项目、免打扰时段筛选，紧急审批可例外；撤销设备后下一条通知不再发送。 |

提前关闭免打扰后，新交付按各设备当前偏好提醒；此前排队的交付保留原到期时间，主动延后和合并不受影响。升级前已经保存的等待时间无法区分来源，仍按原期限结束。多个唤醒并发时，每次只领取未领取的事项；空唤醒不重复显示类别通知。领取后若响应或显示失败，仍可能漏提醒。

普通派工及审批摘要对账号服务可见。不要把机密放入委托、验收条件或审批理由。这里的明文调度协议与[加密备份](user/backup.md)使用不同的数据和授权。

审批倒计时更新只修改剩余时间，保留卡片和操作按钮；审批到期后禁用该卡片的操作。

手机切换工单再回对话时，尽量按可见消息及文本位置恢复阅读；消息不在当前列表或无法定位时回退到原滚动偏移。阅读旧内容时有新消息会显示查看最新的按钮；停在底部或主动发送时跟随最新。位置和提示仅保留在当前登录页面，退出时清除。

管家对话把 Markdown 代码围栏识别为同字符、闭合长度不少于开头且行尾只有空白的结束标记；支持反引号和波浪号围栏，并保留代码语言类名与块内原有换行。复制按钮只去掉最外层围栏后复制完整内容，未闭合围栏则整条回复按文本显示。剪贴板拒绝写入时提示手动选择代码并选中代码内容。HTML 仍作为文本处理。

管家回复表格把未转义竖线作为列分隔符，将 `\|` 显示为单元格内的竖线，适用于表头、普通文字、行内代码和粗体；保留空格裁切后的空单元格及 LF、CRLF、CR 行边界。表头定义列数，超出列数的行把余下内容并到最后一格，避免隐藏结论。表格仍置于可聚焦的横向滚动容器，回复中的围栏代码仍由原复制按钮复制。新回复和恢复到当前对话的历史消息共用该渲染入口。

## 可复现检查

运行 `cargo test --locked -p kiana-pm-core` 和 `python3 scripts/check_wasm_portability.py --strict-all --compile`。按[账号服务说明](../../cloud/README.md)完成 Worker 和 CLI 构建后，设置 `KIANA_TEST_BIN`、`KIANA_PLAYWRIGHT`，在 `cloud` 执行 `npm test`。未设置这两个变量时，涉及终端或浏览器的测试会跳过。

- [双机同组测试](../../cloud/test/pm_cli.test.mjs)分别连接 Durable Object 与文件存储，验证对话、设备选择、派工、确认、重复决定、模型约束和自托管重启。
- [双项目规划测试](../../cloud/test/pm_planner.test.mjs)用两个实际执行者核对自然语言拆单、沙箱执行、设备错配、确认前不派发与手机端设置。
- [协议测试](../../cloud/test/pm_wire.test.mjs)覆盖账号隔离、跨站请求、单次授权与只读连接。
- [浏览器测试](../../cloud/test/pm_web.test.mjs)启动实际执行设备、桌面和手机视口，验证两秒同步、审批继续、超时清屏和窄屏布局。双端审批测试通过 `localhost` 打开本地 Worker，以便 Chromium 用虚拟平台认证器执行真实 WebAuthn 流程。Worker 仅在有效的数字回环 OAuth 夹具已配置且未设置 `PUBLIC_ORIGIN` 时接受此 HTTP 来源。手机审批按钮未在 30 秒内出现时，测试记录执行者请求计数、账号快照的工单与审批状态、手机刷新和推送阶段。桌面对话框未在两秒内关闭时，测试记录手机验证界面状态、决定提交阶段、桌面收到的刷新信号数和 HTTP 响应码。[推送测试](../../cloud/test/push.test.mjs)核验本地 VAPID 请求；[设备推送测试](../../cloud/test/push_devices.test.mjs)覆盖常用设备、登录过期后读取、撤销、过滤与免打扰；[Service Worker 测试](../../cloud/test/push_sw.test.mjs)和[推送存储测试](../../cloud/test/push_sqlite_test.py)覆盖通知收起、落地页与迁移约束。外部 OAuth、模型和推送网关由测试服务代替。
