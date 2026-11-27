# 24 跨会话身份、归属与可见性

> 状态：设计稿（2026-11-27）。本模块编号 24，与 02-work-ledger、03-conversation-focus、04-human-attention、05-pm-orchestrator、07-worker-delegation、11-budget-governor、12-context-compiler、14-workspace-environment、15-receipt-evidence、22-eval-and-gates 同批。
>
> 本文中的“用户提出”只指《Kiana_Work_设计想法总览.md》与《Kiana_Work_对话记录.md》中能定位到原话的内容；“调研新增”是本模块为补足用户方向而增加的模型层，需要单独 review，不能冒充用户已经拍板。

## 职责与边界

**本模块负责**

- **主体（principal）模型**：Person、Agent、Service、System 四类主体，主体 ID 不可变，带 tenant、状态、显示名、合并/墓碑信息。
- **租户（tenant）与成员**：personal tenant 与 shared tenant，成员角色与有效期；它是共享工作区、预算树、成员管理的共同容器。
- **外部身份链接**：GitHub、Slack、邮箱、OIDC 等 provider account 与 principal 的绑定、合并、解绑、改名、撤销；只保存 `(provider, issuer, subject)` 与快照，不保存 provider token。
- **Work 的归属、可见性与转移**：`owner_principal_id`、`created_by_principal_id`、`tenant_id`、`visibility`、`owner_epoch`、转移事件与旧 owner 的残留权利。
- **入口/客户端身份**：TUI、desktop、headless、daemon RPC、extension、test 各自的 client 注册、凭据与作用域；审批记录“谁、从哪个入口、用哪份凭据”。
- **委派链与能力**：Run 的 initiating/subject/actor 链；PM、Worker、Verifier 的可衰减 capability；service principal 的 run_as 语义。
- **身份与归属事件**：append-only、带哈希链的审计日志，支撑 as-of 查询、迁移、回滚与取证。
- **稳定锚点**：为 `work_uid`、审批、证据、预算、删除权提供不随会话消亡的主体锚点。

**本模块不负责**

- Work 状态机、单写 owner 的 fencing/lease、Run 串行规则：归 02-work-ledger。本模块只提供“谁是 owner、owner 是否变了、谁有权请求变更”的主体与授权输入。
- 多端视图同步、焦点收敛、客户端快照/增量：归 03-conversation-focus。本模块只保证多端看到的是同一个 principal 的同一份授权事实。
- 工具权限规则匹配、审批交互、Allow/Deny/Ask 的最终判定：归 approval-center / `kiana-permissions`。本模块回答“是谁”，approval-center 回答“这个动作是否允许”；两者都 fail-closed，任何一方缺失都不得放行。
- provider 凭据的技术存取、刷新、加密：归 `kiana-ai` / `kiana-config`。本模块只规定凭据的**作用域键**（principal、provider、link），不存 token。
- 工作区目录、文件 ACL、容器/沙箱：归 14-workspace-environment。共享目录不等于 Work 可见性。
- 证据的存储、保留、脱敏、GC：归 15-receipt-evidence。本模块只提供证据的 attributed principal 与访问判定。
- 预算计量、限额、追加：归 11-budget-governor。本模块只提供 tenant/user/Work 的身份键与转移后的归属规则。

**信任边界与威胁模型**

1. **身份只从认证上下文注入**：principal_id、tenant_id、client_id、capability 一律来自服务端已验证的凭据/会话，绝不从请求体、query、模型输出或 Work 内容中读取。ADK 的 `BaseSessionService` 把 `user_id` 交给调用方传入，且 `list_sessions` 允许 `user_id=None` 列出所有用户，说明“参数里有 user_id”不等于认证（[20]）。
2. **同 OS 用户是同一信任域**：同一 OS 用户下的多个进程、多个 client 能读取彼此的 0600 文件时，Kiana 无法在软件层阻止恶意进程冒充；本模块防的是“正常入口之间的越权与误用”，不是同用户恶意软件或 root。跨 OS 用户依赖 OS 账户与文件权限；v1 不支持多 OS 用户共享一个 daemon。
3. **身份不等于数据可达**：Work 记录当前按会话存储（`kiana.work_records`，`DocumentSemantics::SESSION`，[2] 约 L40）。本模块提供 `WorkLocator`（work_uid → owner_conversation_id / owner_principal_id / tenant_id）与授权判定，不负责把另一个会话的 Work 数据搬到当前进程；跨进程/跨端读取仍由 02 的 owner 服务/registry 与 03 的同步机制完成。这一点必须说清楚，否则会把“有 principal”误当成“跨端已经能用”。
4. **provider 身份不是 Kiana 身份**：外部 provider 的 login、email、display name 都可能被改名、回收、伪造；只有 provider 断言的稳定 subject 才能作为链接键（[24][25][41][42][43]）。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| 想法 | 来源 | 归属 | 在本模块的落点 |
|---|---|---|---|
| 用户感觉一直在和同一个助手说话，系统围绕可持续的 Work 组织执行 | 总览 L5、L14 | 用户提出 | D1：Work 归属锚到 principal，对话只是入口 |
| 同一个 Work 可以跨会话、跨进程继续 | 对话记录 L1389、L1443 | 用户提出 | D1、D7、D11：principal + locator + 入口身份；数据可达仍由 02/03 |
| Work 保持稳定身份，Run 是执行尝试，任务/运行记录/前台会话不是同一个对象 | 总览 L36-L37 | 用户提出 | D1：work_uid 是 Work 身份，principal 是 owner，conversation 只是写位置 |
| 单一可写 Work owner、其它会话只读引用、fork 默认复制成新 Work | 总览 L48；对话记录 L629-L631 | 历史规格（用户此前转述的 V1.1 裁决） | D1、D4：owner principal + owner conversation + epoch；fork/transfer 边界 |
| 真实 CLI/TUI/RPC 入口与硬门禁，不能拿历史回归总数替代真实入口证据 | 总览 L51 | 用户提出 | D7：每个真实入口独立 client 身份；D12：审批与共享门禁 |
| 验收标准及证据绑定版本，提交不等于接受，旧 Run 晚到只作历史 | 总览 L50 | 历史规格 | D9：history ≠ authority；读历史不恢复执行权 |
| 关注 Codex、Claude Code、omp 的完整度、交互和配置 | 总览 L19 | 用户提出 | D7、D11：入口身份与配置迁移要低摩擦 |
| 通过版本控制或同类机制让事实可回滚 | 总览 L18 | 用户提出，但对象是“事实/上下文”，不是身份 | 只借鉴“版本化 + 可回滚”到 D10/D11 的事件日志与迁移；不能声称用户要求了 principal/tenant |
| 同一 Work 跨会话所有权裁决：work_uid 规范身份、ownerConversationId 唯一可写权威、其它会话只读 WorkReference | 对话记录 L629-L631 | 历史规格 | D1、D2、D5：保留写权规则，补主体与可见性 |
| 多会话同线程共享权限检查器的覆盖风险 | 对话记录 L895 | 用户/此前讨论中提出的风险 | D12：AllowAlways 绑定 approver principal，不绑定全局文件 |
| work 级审批、lease、fencing、跨 Agent 共享上下文尚未产品化 | 对话记录 L1169 | 历史现状判断 | D4、D8、D13：转移/委派/凭据作用域必须与审批、fencing 一起落 |
| **principal 一等主体模型** | 调研新增 | 调研新增 | D1 |
| **tenant 与成员、personal tenant** | 调研新增 | 调研新增 | D2 |
| **Work 默认 private、tenant 可见需显式** | 调研新增 | 调研新增 | D2、D5 |
| **provider 身份复合键、合并/解绑/改名** | 调研新增 | 调研新增 | D3 |
| **Work 转移、委托、break-glass** | 调研新增 | 调研新增 | D4 |
| **capability 三层（read/control/administer）与衰减** | 调研新增 | 调研新增 | D6、D8 |
| **入口 client 注册与 per-entry 凭据** | 调研新增 | 调研新增 | D7 |
| **统一 NotFound、列表/搜索源头过滤** | 调研新增 | 调研新增 | D5 |
| **身份/归属事件哈希链、as-of 查询** | 调研新增 | 调研新增 | D10 |
| **凭据与身份链接分离、按 principal 作用域** | 调研新增 | 调研新增 | D13 |

**必须明确的一句**：用户没有直接提出 principal、tenant、visibility、owner transfer、client registry。它们是为了不破坏用户已经提出的“同一 Work 跨会话/跨进程继续”“单一可写 owner”“真实入口硬门禁”，在多入口、同机多用户、共享工作区条件下不得不补的模型层。调研新增部分不是用户授权，落地前需要逐项 review。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目/机制 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Open SWE：User + UserIdentity（[11]） | `User.id` 默认 uuid7；`UserIdentity` 以 `(provider, external_id)` 为复合主键，`user_id` 外键；login、email、team_id 是可空列；`for_session` 在该行仍持有任一 GitHub identity 时优先用 user_id，改名后的 login 不会落到旧 handle 的新主人 | person 与 provider account 分层；业务表只引用 User.id；改名不重绑历史 | 只覆盖 GitHub/LangSmith；thread 不是 Work；没有本地多入口与 tenant |
| Open SWE：bot 与 person principal（[12]） | `Principal.kind` 为 bot/person；所有 service key 都是同一个 bot，轮换 key 仍读得到旧线程；机器只能建 system thread；`_assert_started_it` 用 `started_by_id` 完全相等，否则 404 | 机器主体与人不混；轮换凭据不换主体；用 404 防枚举 | 面向 LangSmith 线程；bot 的 workspace 语义不能直接套到本地 |
| Open SWE：分享（[13][14]） | `thread_is_private` = visibility != public；私有仅 owner/admin 可读；只有 owner 能 prompt/approve/open shell；`share_thread` 只允许 owner、必须 private、忙时拒绝，分享前删 browser 状态并失效缓存 GitHub token；`continue_thread_privately` 复制到调用者新 private thread | 分享前剥离凭据/运行状态；私有复制而不是原地升权 | 线程级而非 Work 级；没有 tenant 成员模型 |
| Mastra：会话访问与凭据（[15][16][17]） | `principal = resolveAuthenticatedCredentialTenant(requestContext)`，不信任客户端传 owner/scope；`tenant = {orgId, userId, credentialScope: run\|session}`；private 必须本人；`canSwitchSessionModel` 只有 owner；读拒绝用 404；owner change 会 abort active run 并在每条 thread 写 reactive signal；撤销后 billing scope 保留但历史不恢复 run authority | principal 从认证凭据解析；owner-only 的高危动作；转移/换 owner 前中止运行；history ≠ authority | 服务端托管多租户，Kiana 本地没有中央认证；Slack/worker session 禁止改 owner 的规则不能直接用于“人换机/离职” |
| AgentScope：资源引用（[18]） | `ResourceRef(owner_id, resource_id)`，权限 READ/EDIT；策略把 viewer_id 映射到可访问的跨 owner 资源；策略本身不管用户、组、成员、分享记录 | 跨 owner 用引用而不是复制；权限枚举最小；策略与资源存储分离 | 策略外置且默认 READ；没有 tenant/transfer/审批语义 |
| AG2：Passport（[19]） | `agent_id` 由 hub 在注册时盖章，任一字段变更需 unregister + re-register 并换新 id；`AuthBlock` 有 scheme、issuer、audience、key_fingerprint、claim；kind 区分 agent/human/remote_agent | 运行主体身份由权威方盖章、不可就地改；认证材料与身份记录分离 | 面向 agent 网络注册；没有 Work 归属与人的账号体系 |
| Google ADK：会话作用域（[20]） | `(app_name, user_id, session_id)` 三元作用域；`BaseSessionService` 的 `user_id` 由调用方传入，`list_sessions` 允许 `user_id=None` 列出所有用户 | 三元作用域的表达方式 | 参数不是认证；不能照搬其“调用方给 user_id”的信任模型 |
| OpenHands Cloud：personal org 与预算（[21]） | `CloudOrganization.is_personal`，注释明确 `org_id === user_id` 是 personal workspace 的 source of truth；`CloudMyBudget` 有 per-user 和 org 两级限额；service account 的 id 可作为 Automations 的 `run_as` user；legacy API key 缺 org 时 400 | 个人租户、预算按人/组织、service account 代跑、legacy 凭据显式拒绝 | 只读到客户端类型与注释，服务端 org/成员/预算语义未核实（附录 U2） |
| OpenHands 自托管（[48]） | 文档明确面向 single user；用 `LOCAL_BACKEND_API_KEY` 保护 `/api/*`，公开模式要求 `X-Session-API-Key` | v1 单用户范围要写清楚；关键 API 必须有 key | 单用户假设不能覆盖共享工作区；一个 key 不区分入口 |
| Codex：用户与账号分离（[22]） | `TokenData` 有 `chatgpt_user_id` 与 `chatgpt_account_id`；`login_owner_id` 标识一次完成的登录，token 轮换保留它；`oauth_provenance {issuer, client_id}` 注释“never infer authority from unverified token claims” | 人、账号/工作区、登录代次三层分离；不从未验证 claim 推权限 | 绑定 OpenAI 账号体系；Kiana 需要本地与多 provider |
| Claude Code：会话入口凭据（[49]） | session ingress token 从环境变量、file descriptor、well-known 文件读取，按会话使用；SSE transport 注入 auth headers | 入口/会话专用短时凭据；用 FD/文件继承降低摩擦 | 云端会话入口；不能直接作为本地多入口方案 |
| Slack：用户与团队（[51]） | 用户 id 在 workspace 内稳定，需与 `team_id` 组合；display name 可改、不是标识 | 复合键；显示名只作展示 | 不把 Slack 作为 Kiana 主身份 |
| GitHub：用户名（[43]） | 改用户名后旧用户名可被他人认领，旧引用不会自动重定向 | 绝不用 login 作主键；改名只更新快照 | 数字 account id 的不可变性未核实（附录 U1），不能依赖 |
| Zanzibar（[23]） | relation tuple、userset、zookie、single snapshot；按对象授权 | Work 级 per-object 授权；一致性 token | 全球规模的中心化服务，tuple 存储与跨区一致性成本高，Kiana 不能照搬 |
| OIDC / SCIM（[24][25]） | OIDC 用 `issuer + sub` 标识主体，email 不是身份键；SCIM 区分 `id`（稳定）、`externalId`（域内）、`userName`（唯一但可变） | 复合键；稳定 id 与可变属性分层 | 需要 provider 正确实现；自建 IdP 的 subject 质量参差 |
| RFC 8693 / Authenticated Delegation（[26][30]） | 明确 impersonation 与 delegation 的区别，`act`/`may_act` 表达代理链 | Run 记录 actor chain；Agent 不等于人 | 概念/协议层，不提供 Kiana 的 Work 语义与实现 |
| Macaroons（[27]） | capability 可attenuate，第三方 caveat；论文报告端到端新增约 470µs 延迟 | PM/Worker 只能收窄 capability | 引入新密码学依赖与格式；Kiana 需要先评审依赖 |
| Progent / CaMeL（[28][29]） | 用策略在更新时做收窄/扩张检查；工具调用用确定性 schema；CaMeL 把 plan 与 execution 分离，AgentDojo 上安全策略下任务完成率 77%、无防御 84% | 默认拒绝、权限收窄、计划/执行分离 | 研究原型，覆盖与延迟有限；CaMeL §6.4 自列限制 |
| BeyondCorp（[31]） | 每次请求按用户+设备授权，默认拒绝，不靠网络位置 | 每次请求复核；入口/设备维度 | 依赖企业设备清单与证书，消费级桌面不具备 |
| MCP 安全实践（[32][33]） | confused deputy、token passthrough、session id 不能当认证；生态研究统计了大量 server 与攻击面 | 不信任 session id；不把用户 token 透传给下游 | 协议特定；不能直接解决 Work 归属 |
| Firecracker（[34]） | microVM 提供强隔离 | 隔离是有谱系的，要声明等级 | macOS/Windows 不可用；Kiana 不是 VM 架构 |
| PROV-O / Crosby 日志（[35][36]） | `wasAttributedTo`/`wasGeneratedBy`/`wasDerivedFrom`；哈希链可检测篡改 | 证据归属不可改写；身份事件 append-only | 不提供访问控制；单机日志无法抵抗 root |
| Zep / Collaborative Memory（[39][50]） | Zep 用 bi-temporal 有效区间；Collaborative Memory 把记忆分 private/shared 两层，带 provenance 与时变 user-agent-resource 权限 | membership/link 的 as-of 查询；私有/共享两层；provenance | 面向 memory，不是 Work 与审批；不能直接套预算/转移 |
| TheAgentCompany（[40]） | 共享 workspace 中有 17 个 NPC 同事，Agent 必须与同事、文件、流程交互；v3 中 Gemini-2.5-Pro 自主完成 30.3%、部分完成 39.3%、平均 27.2 步、$4.2，GPT-4o 8.6% | 共享环境下的身份混淆是真实问题；评测要含多人环境 | 基准环境，不是产品身份系统 |

## 研究证据（支持 / 反面，分开列）

### 支持

1. **细粒度 per-object 授权在生产规模可行**。Zanzibar 用 relation tuple、userset 与 zookie 支撑 Google 多产品的对象级授权（[23]）。含义：Work 级 read/control/administer 不必发明新模型；但 Kiana 首期用本地快照 + 简单 grant，不照搬全球 tuple store。
2. **稳定主体键与可变属性必须分层**。OIDC 的 `issuer + sub` 是主体标识，email 不是；SCIM 明确 `id`、`externalId`、`userName` 的不同稳定性（[24][25]）。含义：IdentityLink 只能以 `(provider, issuer, subject)` 为键。
3. **改名不重绑在实践中可做到**。Open SWE 的 `UserIdentity` 复合主键与 `for_session` 优先 user_id 的逻辑，使改名后的 login 不会把旧 Work 交给新 handle 的主人（[11]）。含义：D3 的 target 行为有工程先例。
4. **principal 应从认证凭据解析，且高危动作 owner-only**。Mastra 从 `requestContext` 解析 tenant，private 必须本人，`canSwitchSessionModel` 只有 owner，owner change 会 abort active run；撤销后 billing scope 保留但历史不恢复 run authority（[15][16][17]）。含义：D1/D4/D6/D9 的组合有产品级参照。
5. **机器主体与人不混**。Open SWE 的 bot 是所有 service key 的同一主体，轮换 key 仍读旧线程，机器只能建 system thread（[12]）；AG2 的 `agent_id` 由 hub 盖章、变更需重注册换新 id（[19]）。含义：Service/Agent principal 需要独立 kind 与不可变 id。
6. **跨 owner 资源用引用与最小权限**。AgentScope 的 `ResourceRef(owner_id, resource_id)` + READ/EDIT，把跨 owner 访问表达成策略输出（[18]）。含义：D6 的能力枚举可以保持很小。
7. **个人租户、预算与 service account 代跑有产品先例**。OpenHands Cloud 的 personal org 以 `org_id === user_id` 为 source of truth，预算分 per-user 与 org，service account 可作 `run_as`（[21]）。含义：D2/D8 的 tenant 与 run_as 不是空想；但服务端语义未核实（附录 U2）。
8. **人、账号、登录代次是三层**。Codex 的 `chatgpt_user_id`、`chatgpt_account_id`、`login_owner_id` 与 `oauth_provenance` 注释“never infer authority from unverified token claims”（[22]）。含义：D3 的 link 与 D7 的凭据 provenance 需要分层。
9. **委派有标准词汇**。RFC 8693 区分 impersonation 与 delegation，并用 `act`/`may_act` 表达代理链；Authenticated Delegation 把 user ID-token、Agent-ID token、Delegation Token 分开（[26][30]）。含义：D8 的 actor_chain 有可对齐的语义。
10. **capability 衰减与权限收窄能降低攻击面**。Macaroons 支持可验证的 attenuation（端到端约 470µs 新增延迟，[27]）；Progent 在策略更新时用 Z3 检查收窄/扩张，工具调用用确定性 JSON schema；CaMeL 把 plan/execution 分离，在 AgentDojo 上带安全策略完成率 77%、无防御 84%（[28][29]）。含义：D8 的“PM 只能收窄”有依据，但不能把研究原型的延迟/覆盖率直接当成 Kiana 指标。
11. **默认拒绝与每次请求复核是安全基线**。BeyondCorp 每次请求按用户+设备授权（[31]）；MCP 安全实践明确 session id 不能当认证、token 不得透传、要防 confused deputy（[32]）。含义：D5/D7 的 fail-closed 不是过度设计。
12. **归属与审计需要不可变记录**。PROV-O 的 `wasAttributedTo`/`wasGeneratedBy`/`wasDerivedFrom` 与 Crosby 的哈希链日志（[35][36]）支持“转移不改写历史归属、事件可取证”。含义：D9/D10 的边界成立。
13. **共享记忆/知识会被投毒，来源与写权限必须记录**。PoisonedRAG 在每条目标问题注入 5 条文本即可达到约 90% 攻击成功率（black-box，[38]）；AgentPoison 表明极低比例投毒也能高成功率触发目标行为（[37]）。含义：D5/D9 的证据 provenance 与写权限不是可选项。
14. **多用户共享需要 private/shared 两层与时变权限**。Collaborative Memory 把记忆分为 private 与 shared，带不可变 provenance 和时变 user-agent-resource 权限（[50]）；Zep 用 bi-temporal 有效区间表达事实生效/失效（[39]）。含义：D2/D3/D5 的 as-of 与默认私有有研究参照。
15. **共享工作区是现实评测条件**。TheAgentCompany 的环境包含 17 个 NPC 同事，Agent 需要与同事、文件、流程交互；v3 中较强模型也只自主完成约 30% 任务（[40]）。含义：身份与归属必须在多人环境里测，而不是只在单用户脚本里测。
16. **入口专用凭据可以低摩擦**。Claude Code 的 session ingress token 支持环境变量、FD、well-known 文件三种来源（[49]）；OpenHands 自托管用 `LOCAL_BACKEND_API_KEY` 保护 `/api/*` 且明确 single user（[48]）。含义：D7 的多 client token 不必牺牲全部易用性，但 v1 要限制单用户。

### 反面

1. **名字不是身份**。GitHub 改用户名后旧名可被他人认领，旧引用不重定向（[43]）。任何把 login/display name 当主键或做历史重绑的方案都会把 Work 交给错误的人。
2. **邮箱不是身份**。nOAuth 利用 Azure AD 可变的 `email` claim 实现 account takeover，报告超过 $75,000 赏金、影响数百应用、两家 provider，披露日 2023-06-20（[42]）。email-only 合并必须禁止。
3. **自动继承会放大 pre-hijacking**。Microsoft 的 pre-hijacked accounts 研究表明，攻击者可先用受害者邮箱注册，受害者后续用同一邮箱登录会继承攻击者设置（[41]）。新 link 不得自动继承既有 Work 或权限。
4. **调用方传参不是认证**。ADK 的 `BaseSessionService` 让调用方传 `user_id`，`list_sessions` 还能 `user_id=None` 列出所有用户（[20]）。如果 Kiana 的协议接受请求体里的 principal_id，就等于重犯这个错误。
5. **session id 不是认证**。MCP 安全实践明确 session id 不能被当作认证凭据，且要防 confused deputy 与 token passthrough（[32]）；生态研究也把 session/授权混淆列为主要攻击面（[33]）。审批和 Work 访问不能只凭“当前会话”。
6. **跨用户缓存会泄漏**。OpenAI 2023-03 的 ChatGPT 故障由 Redis 客户端库缺陷导致部分用户看到他人对话标题（[44]）。授权结果、Work 摘要、列表缓存必须按 principal/tenant 分区，或每次复核。
7. **默认开放会出事**。UpGuard 2021 报告 Microsoft Power Apps 因 OData 默认匿名可访问导致大量记录暴露（[45]）。visibility 缺失或未知必须按 private 处理，不能按“方便”处理。
8. **有读权不等于内容安全**。PromptArmor 演示了通过公开频道注入让 Slack AI 泄露私有频道内容（[46]）。即使可见性判定正确，进入上下文的 Work 内容仍可能被注入；身份模块不能替代 12-context-compiler 的 data-not-instruction 与出口过滤。
9. **模型判断不能作归属裁决**。LLM-as-a-judge 与人类偏好的一致率约 80% 以上（MT-Bench 85%、Arena 87%，[47]），不足以承担“这个 Work 属于谁/这条证据算谁的”的高风险判定；归属必须是确定性数据库事实。
10. **完整 ReBAC 的成本不能忽略**。Zanzibar 是中心化全球系统（[23]）；Kiana 本地单节点的 tuple 求值/事件一致性成本没有测量（附录 U6），不能假设“照搬 Zanzibar 就免费”。
11. **强隔离有平台限制**。Firecracker 是 Linux KVM microVM（[34]），不覆盖 macOS/Windows；Kiana 不能把“同机多用户隔离”建立在 Firecracker 上。
12. **没有现成产品先例的部分**。多 OS 用户共享一个 daemon、private Work 的人对人转移、转移后的 pending approval/预算规则，均未找到可引用的产品实现（附录 U3/U8），因此 D4 必须自己定义并测试，不能宣称“业界已验证”。

## 设计决策（D1, D2...）

### D1：Work 归属锚到 principal，conversation 只是写位置

- **决策**：`kiana.work_records` 升到 v2，`WorkHeader` 增加 `tenant_id`、`owner_principal_id`、`created_by_principal_id`、`visibility`、`owner_epoch`、`identity_event_seq`；保留 `owner_conversation_id` 作为“唯一写位置”与 fencing 输入，但它不再是归属本身。读/控/管理权由 `principal × tenant × visibility × grant` 计算；写权必须同时满足 `owner_principal_id`、`owner_conversation_id`、`owner_epoch` 三者匹配。`fork_copy` 默认继承 owner principal（同一 principal 派生新 Work）；跨 principal 的派生只能走 transfer 或显式 import/claim，不得静默改 owner。
- **理由**：conversation 是执行位置，会 fork、detach、换端、被归档；principal 才是审批、预算、证据、删除权的稳定锚点。用户要求“同一个 Work 跨会话/跨进程继续”，如果 owner 仍是会话，会话消失后 Work 就没有可授权的主体。WORK-DOMAIN-MODEL 已经把 `work_uid` 定为规范身份、把 Conversation 定为关联而不是身份（[1] §7），本决策只是把“owner”从会话提升到主体，并保留会话的写权作用。
- **依据**：[1] §7、§11、§12；[2] 约 L980-L1025（WorkHeader 字段）、L1099-L1100（`is_writable_by`）、L1410-L1460（SetState owner 校验）；[11]（User 与 UserIdentity 分层）；[15][16]（principal 从凭据解析、owner-only 控制）；[20]（反例：调用方传 user_id 不可信）；[21]（personal org 与 user 绑定）。
- **反面证据与应对**：ADK 的 `user_id` 由调用方传入（[20]），说明“有 user 字段”不等于有可信主体；Kiana 现有 `ownerConversationId` 已经能挡住跨会话写（[2] L1410-L1460），引入 principal 会带来迁移与双写风险。应对：principal 只从认证上下文注入；写路径仍先校验 owner conversation + epoch；principal 与 conversation 必须同时成立，任一不匹配返回冲突；迁移把所有旧 Work 映射到本地 principal 并写 baseline 事件，不允许“有 principal 就能写”。
- **被否决的备选**：
  - 保持 conversation 为唯一 owner：否决。跨会话/跨入口继续时必须重建 owner，审批与预算没有稳定主体；多端场景直接失效。
  - principal 只进审计、不参与授权：否决。审批、证据访问、预算仍无法回答“算谁的”，只是多了一列日志。
  - owner 设成 `(principal, conversation)` 复合键：否决。复合键会在 fork/detach/换端时产生多个 owner，违反单一可写 owner；principal 与 conversation 是“归属”与“写位置”两个维度，不应压成一个键。

### D2：tenant 始终存在，personal tenant 独立生成；Work 默认 private，隔离等级显式声明

- **决策**：每个安装创建一个 `Tenant { tenant_id, kind: personal|shared, name }`，personal tenant 的 id 独立生成（不复用 principal_id），安装者 principal 是 owner；每个 Work 必属一个 tenant，`owner_principal_id` 必须是该 tenant 的 active member（personal tenant 的 owner 天然满足）。Work `visibility` 首期只有 `private`（默认）与 `tenant`；`tenant` 必须由 owner 显式设置并写事件。共享工作区 = tenant membership + 显式 Work 可见性，不等于共享目录。隔离等级固定声明为：同 principal 多会话/多入口 = 逻辑隔离（同一主体，按 client 限权）；同 OS 用户多进程 = 进程/凭据隔离（不防同用户恶意软件）；不同 OS 用户 = OS 账户 + 各自 install identity，v1 不支持共享 daemon；共享目录/网络盘 = 文件 ACL 软隔离，不改变 Work 可见性。
- **理由**：Q1 要求回答“单用户多会话、同机多用户、共享工作区如何判定，默认可见性是什么”。没有 tenant，共享工作区与预算树（11 的 tenant → user → Work → Run）没有容器；默认 tenant 可见会把私有工作暴露给同租户所有人。personal tenant 独立 id 而不是 `tenant_id == principal_id`，是为了将来支持“一个人属于多个 tenant”和“tenant 转让/合并”时不改 Work 的归属键。
- **依据**：[13]（private 默认、私有仅 owner/admin 可读）；[15]（同 org 非 private 才可读、private 必须本人）；[16]（tenant 从认证凭据解析、credentialScope）；[21]（personal org、per-user/org 预算）；[48]（单用户自托管是明确的产品范围）；[11]（User 与 provider account 分层，tenant 不是 provider 概念）。
- **反面证据与应对**：共享有真实协作价值——Mastra 允许同 org 读非 private 会话（[15]），Open SWE 有 workspace thread（[13]）；默认 private 可能让同事“看不到我已经做完的 Work”。应对：owner 一键显式设 tenant 可见并写审计；UI 在创建/分享时明确显示当前可见性；同一 OS 用户的合法共享通过 tenant membership 完成；绝不把“同目录/同机器”隐式解释为可见。另一反面是 personal tenant 独立 id 增加一次解析，但换来实现自由度，值得。
- **被否决的备选**：
  - 不做 tenant，只用 principal：否决。共享工作区、成员管理、预算树、租户级保留策略都没有归属容器；以后补 tenant 要给所有 Work 做第二次迁移。
  - 默认 tenant 可见：否决。违反 fail-closed，且同机/同组织不等于同意公开；Power Apps 的默认开放事故是直接反例（[45]）。
  - 用文件系统目录/仓库作为可见性：否决。目录是 14-workspace-environment 的 ACL，不能表达 Work 的 owner、grant、审批与转移；共享仓库也不代表共享证据。

### D3：外部身份用 `(provider, issuer, subject)` 复合键；email/login 只作提示；合并需证明，解绑不改历史

- **决策**：`IdentityLink` 的稳定键是 `(provider, issuer, subject)`；Slack 的 subject 取 `(team_id, user_id)`；`login`、`email`、`display_name`、`avatar` 只是带时间戳的快照列，不是键。email 只有在 provider 断言已验证（如 OIDC `email_verified`）且本次登录带 nonce 时，才可作为“合并候选”，不能单独作为合并依据。合并两个 principal 必须双方都已认证（或一方 owner 确认 + 另一方重新认证），冲突返回 409；合并写 `merged_into` alias 与事件，**不重写任何历史 Work 的 owner 字段**。解绑只关闭 `valid_to`，不删除 link；同名/同 email 重新登录不会自动接管旧 principal。provider 改名只更新快照。删除 principal 写 tombstone，PII 按保留策略脱敏/加密销毁；被删除主体拥有的 Work 在继续写之前必须 transfer 或 break-glass。pre-hijack 防护：pending link 不继承任何既有 Work、grant、审批；首次完成认证后只得到新会话，要访问旧 Work 必须显式 claim/transfer 并经 owner 或管理员确认。
- **理由**：Q2 要求“GitHub/Slack/邮箱等 provider 身份如何归并到同一 principal；改名、换 workspace、撤销授权后历史 Work 归属如何稳定”。只有 provider 断言的稳定 subject 能满足“稳定”；login/email 都会变、会被回收、会被伪造。merging 是不可逆的高风险动作，必须有双方证明与审计。
- **依据**：[11]（`UserIdentity` 复合键、`for_session` 改名保护）；[24]（OIDC issuer+sub、email 非身份）；[25]（SCIM id/externalId/userName 分层）；[41]（pre-hijacked accounts）；[42]（nOAuth email 可变导致接管）；[43]（GitHub 旧用户名可被认领）；[51]（Slack team_id+user_id）。
- **反面证据与应对**：严格规则会造成“同一个人两个 principal、Work 分裂”，用户也可能期望“换邮箱后历史自动跟过来”。应对：提供显式合并申请、as-of 查询与审计；同一 `(issuer, sub)` 重新登录可自动重链（不新建 principal）；无法证明的合并只建 alias 供搜索提示，不自动授权；误合并留存 link 事件与拆分事件，允许管理员按证据拆分（不静默删除历史）。另一个反面是部分自建 IdP 的 subject 不稳定或为空；这类 provider 标为低保障（assurance=unverified），只允许会话级链接，不参与 Work 归属合并。
- **被否决的备选**：
  - email 作主键：否决。nOAuth 已证明可变 email 可导致接管（[42]）；pre-hijack 会继承他人身份（[41]）。
  - login/username 作主键：否决。GitHub 旧名可被认领（[43]），改名会把历史 Work 交给新主人。
  - provider 全量自动合并（同 email/同名字就合）：否决。false merge 无法安全回滚，且会把两个真人的 Work 混在一起。

### D4：Owner transfer 是一等审计事件；epoch CAS、先停运行、作废待批、历史不改写

- **决策**：新增 `TransferOwner` 事件与命令，请求包含 `work_uid`、`from_principal_id`、`to_principal_id`、`expected_owner_epoch`、`expected_work_revision`、`reason`、可选的 `break_glass_approval_id`。只有当前 owner（或 tenant owner 的 break-glass，带审批与审计）能发起；跨 tenant 默认禁止，只能 fork 成新 Work。提交顺序固定为：(1) 停止接纳新写；(2) 中止 active Run 并有界等待停止（默认 10s，超时拒绝 transfer）；(3) 作废所有 pending approvals，原因 `SupersededByOwnerTransfer`；(4) 清空旧 owner 的 live 上下文/缓存/临时 capability；(5) 追加 `TransferIntent` 事件；(6) 在 Work 账本事务内更新 `owner_principal_id`、`owner_epoch`、`identity_event_seq`；(7) 追加 `TransferCommitted` 事件；(8) 通知新旧 owner。旧 owner 默认失去读权，只能通过显式 `grant(read)` 保留只读引用；证据的 `wasAttributedTo` 保留原主体；预算历史留在旧 owner，转移后的新花费记新 owner；channel/run 派生的 Work（由外部渠道或某次 Run 自动创建）不可转移，只能 fork。
- **理由**：Q3 要求回答“转移后旧 owner 只读引用、未完成审批、证据访问、预算归属如何处理”。如果只改 owner 字段，旧 owner 的 pending approval 可能在新 owner 名下被消费，active run 可能继续以旧授权执行，证据会被误记为新 owner。必须在同一个协调事务里切断这三条。`owner_epoch` 同时是 02 的写 fencing 代次，transfer 必须推进它，才能让旧 writer 的写全部失效。
- **依据**：[16]（撤销后 billing scope 保留、history 不恢复 run authority）；[17]（owner change 先 abort active run、再写 reactive signal）；[2]（owner_epoch 与 SetState/写校验）；[21]（预算按 user/org 归属）；[36]（PROV-O 归属关系）；[13]（private 复制而非原地升权）。
- **反面证据与应对**：没有找到“人对人的 private Work 转移”产品先例（附录 U3/U8）；Mastra 反而禁止 Slack/worker session 改 owner（[17]），说明按来源限制转移是合理的。Kiana 的本地 Work 所有权属于人，换机、离职、交接是真实需求，不能照抄“禁止”。应对：私有 Work 转移要求目标 principal 显式接受（拒绝/超时则保持原 owner），或 tenant owner 走 break-glass 并写审批；转移前做 checkpoint，接受方以新 Run 恢复，不继承旧 Run 的 approval。另一个反面是“中止运行会打断长任务”；应对是把“能否在 10s 内停止”作为 transfer 的前置条件，不能停就拒绝，而不是让新 owner 继承未完成动作。
- **被否决的备选**：
  - 直接改 `owner_conversation_id`：否决。principal 没变，审批、预算、证据仍记旧人；且绕过 epoch，旧 writer 可能继续写。
  - 只允许 fork 新 Work、不做 transfer：否决。对“我的 Work 换一台机器继续”会造成 Work 分裂、证据链断裂；transfer 是必要的，但要严格。
  - 照抄 Mastra 禁止 private Work 转移：否决。Mastra 的 Slack/worker session 是渠道/运行派生对象，Kiana 的 private Work 是人的财产；禁止会让用户无法交接。保留“channel/run 派生不可转移”的边界即可。

### D5：可见性求值默认拒绝；未授权统一 NotFound；列表/搜索在源头过滤；变更分两阶段

- **决策**：授权求值顺序固定为：client/credential 有效 → principal active → tenant membership active → Work visibility → grant/capability → 动作特定策略（approval-center）。`private` 只给 owner principal；`tenant` 给该 tenant 所有 active member 的 `read`，`control`/`administer` 仍需 owner 或显式 grant。任何未授权的读、列表、搜索、导出、详情统一返回 `NotFound`（不区分“不存在”与“无权限”），拒绝原因只写本地诊断日志（带 request_id、work_uid、principal，仅 owner/tenant owner 可查）。列表与搜索必须在存储层按 principal/tenant 过滤，禁止先取全量再后置过滤。可见性变更分两阶段：**收紧**时先撤下游索引/缓存/分享链接，再改 header；**放宽**时先改 header，再物化索引/缓存；事件记录 `intent`/`committed`，崩溃恢复按事件重放。`visibility` 缺失、未知、NULL、解析失败一律按 `private` 处理，迁移校验拒绝空值。
- **理由**：Q1 要求默认可见性；Q4 要求防止一个入口以另一个入口身份访问。Zanzibar 的 per-object 模型说明 Work 级判定可行（[23]），但本地实现必须简单、确定、可测试。404 而不是 403 是为了不泄露 Work 是否存在、是否被转移；列表后置过滤会通过计数、排序、分页侧信道泄漏。
- **依据**：[23]（per-object 授权与一致性 token）；[13]（private 仅 owner/admin、共享前剥离）；[15][16]（读拒绝 404、private 必须本人）；[32]（默认拒绝、session 不作认证）；[44]（跨用户缓存泄漏）；[46]（有读权仍可能被注入外泄）。
- **反面证据与应对**：404 会增加排障难度；本地单用户可能觉得“直接告诉我没权限”更友好。应对：owner 在自己的 Work 上仍得到真实错误；诊断日志保留完整原因，CLI 提供 `kiana identity explain <work>`（仅 owner/tenant owner）；未授权方只看到 NotFound。Slack AI 的案例说明可见性判定正确也不等于内容安全（[46]），因此 D5 必须与 12 的 data-not-instruction、15 的导出脱敏配合，不能宣称“可见性通过就安全”。
- **被否决的备选**：
  - 只靠 header 的 visibility enum：否决。无法表达按人/按组的 grant、过期、只读引用；转移后旧 owner 的只读也无法表达。
  - 列表先查全量后过滤：否决。计数/分页/排序会泄漏私有 Work 的存在与活跃度。
  - 未授权返回 403：否决。会暴露 Work 存在；Mastra/Open SWE 都选择 404（[15][12]）。
  - 可见性变更只改 header、不管理索引：否决。收紧时会出现“header 已 private、搜索仍能命中”的窗口。

### D6：能力分 read / control / administer；owner 默认全有；服务端逐写路径复核

- **决策**：`Capability` 固定为 `read`（看内容、证据、列表）、`control`（prompt、approve、abort、resume、启停 Worker）、`administer`（转移、可见性、成员、删除、预算追加、模型切换、client 注册/撤销）。owner principal 默认拥有三者；tenant member 默认只有 `read`（且仅对 visibility=tenant 的 Work）；PM 在自己拥有的 Work 上有 `control`，在子 Work 上由 delegation 收窄；Verifier 只有 `read` + 受控测试运行。UI 只显示服务端下发的 capability 标志用于隐藏按钮，服务端在每条写路径独立复核；不信任 UI 状态、请求体 capability、模型输出。高危动作（转移、可见性、成员、预算、模型切换）只认 `administer`，不能由 `control` 推导。
- **理由**：Q3/Q4 要求“转移后旧 owner 只读”“防止一个入口以另一个入口身份审批”。单一 owner 全权、其他人只读过于粗糙：PM 需要执行控制但不能改归属；Worker 需要工具但不能审批自己；Verifier 需要读证据但不能写结论。把 read/control/administer 分开，能让 05/07 的 PM/Worker/Verifier 各自拿到最小集合。
- **依据**：[15]（`canSwitchSessionModel` 只有 owner）；[18]（READ/EDIT 两档资源权限）；[28][29]（权限收窄、plan/exec 分离）；[17]（Slack/worker session 不能改 owner）；[16]（credentialScope 区分 run/session）。
- **反面证据与应对**：三层能力比“owner/其他人”复杂，可能过度限制 PM 推进；研究原型（Progent/CaMeL）的覆盖与延迟不能直接用于产品（[28][29]）。应对：PM 在自己 Work 上有完整 control；子 Work 的 delegation 默认继承 control，只有扩大 scope/预算/跨 Work 才需 owner 批准；能力矩阵用表驱动测试，任何新动作必须显式映射到三档之一，不能默认放行。
- **被否决的备选**：
  - 单一 owner 全权、其他只读：否决。PM/Worker 无法执行；若给所有 agent 全权，审批与归属会被代理滥用。
  - 按入口给权限（TUI 高、headless 低）：否决。入口是攻击面，不是权限来源；同一个人的 desktop 与 TUI 应同一主体，只是 client 受限。
  - 用现有 `created_by` 角色字符串授权：否决。`created_by` 只是 user/delegate/migration/fork/import 的来源标记（[2]），不是可认证主体，不能承载权限。

### D7：每个真实入口注册 client，独立凭据绑定 principal；daemon 不继承登录态；审批记录入口

- **决策**：新增 `Client { client_id, kind: tui|desktop|headless|daemon_rpc|extension|test, principal_id, tenant_id, secret_hash, scopes, created_at_ms, revoked_at_ms }`。每个真实入口在安装时自动注册自己的 client，拿到 0600 的令牌文件或通过父进程 env/FD 注入；会话凭据是短时 token（HMAC 签名的 claims：client_id、principal_id、tenant_id、purpose、exp、nonce），不是长期共享 bearer。daemon 的每个 `/api/*` 请求必须带 client token；`/healthz` 匿名；**绝不接受请求体/query 里的 principal_id、tenant_id、owner、capability**；未注册/已撤销 client 在路由前 401。Unix 用 0600 UDS + peer uid 校验；TCP 必须显式 `--listen` + TLS 或 loopback，且只接受已注册 token。审批记录增加 `principal_id`、`client_id`、`credential_id`、`actor_chain`。现有 `--serve-token` 迁移为一个注册的 `legacy-cli` client，绑定本地 principal，只有 read/control、没有 administer，并打印迁移警告；新入口重新签发各自 token。
- **理由**：Q4 要求“本地 daemon、TUI、desktop、headless 是否共享同一 principal？凭据与作用域如何隔离，如何防止一个入口以另一个入口身份审批”。现状是 daemon 一个全局 bearer（从 argv 取或自动生成、打印到 stderr，[8]），任何本地进程拿到它就能以人类身份审批；MCP 的 confused deputy 与“session 不作认证”说明不能靠会话/网络位置（[32]）。Claude Code 的 session ingress token 证明入口专用凭据可以做到低摩擦（[49]）。
- **依据**：[8]（app.rs 约 L2933/L2963/L2993、args.rs L250/L690）；[4]（owner.json/owner.lock 但只防写不防读）；[6][7]（审批无 principal/client 字段）；[22]（login provenance、不从未验证 claim 推权限）；[32]（confused deputy、token passthrough）；[49]（per-session token 的 env/FD/文件继承）。
- **反面证据与应对**：多 token 会增加运维与脚本迁移成本；OpenHands 自托管只用一个 `LOCAL_BACKEND_API_KEY` 也能工作（[48]），说明单 key 在单用户场景足够。应对：安装时自动注册真实入口并写 0600 token；TUI/desktop 由父进程通过 env/FD 注入，用户无需手工管理；保留 legacy token 但降权（不能 administer、不能转移/改可见性），并提示 `kiana identity client migrate`；单用户可按需关闭“每入口隔离”，但默认开启。另一个反面是 TCP 上的 token 仍可能被同机进程窃取；威胁模型已声明同 OS 用户恶意软件不在防护范围。
- **被否决的备选**：
  - 继续共享一个 bearer（现状）：否决。任何本地进程可冒充人类审批、改归属、读私有 Work。
  - 用 OS uid 作为身份：否决。同一 uid 下的 TUI/desktop/headless 无法区分；TCP 连接没有 uid；且无法表达“这个入口没有 administer”。
  - 只给 daemon 加 token、不绑定 principal/client：否决。仍无法阻止一个入口以另一个入口身份审批，也无法审计“谁批的”。

### D8：Agent/Service 是独立 principal；Run 记 actor 链；PM 只能收窄 capability

- **决策**：`PrincipalKind` 固定为 `person | agent | service | system`。Run 记录 `initiating_principal_id`（发起的人/服务）、`subject_principal_id`（实际执行主体）、`actor_chain`（按 RFC 8693 的 act 语义，从发起者到当前执行者）。Service principal（daemon、自动化、外部集成）不拥有交互 Work，只能以 `run_as` 代跑；agent principal 可以拥有由 service/agent 自主发起、且不需要用户直接可见的 agent-scoped Work；用户发起的 Work 默认由用户拥有，agent 只拿 delegated control。跨主体/跨 Work 的动作使用 HMAC 链式 capability：`{ work_uid, run_id, actions, scope, expiry, owner_epoch, client_id, parent_hash }`，子 capability 必须是父集的衰减（动作、scope、过期都不放宽）；扩大必须由 owner 经 approval-center 批准。PM 的 control 只覆盖被分配的子 Work；Verifier 只有 read + 受控测试；任何 agent 不能批准自己的 Run 或给自己发 capability。
- **理由**：Q3/Q4 要求回答“Work 能否委托”“审批算谁的”“预算算谁的”。如果把 agent 当 person，审批记录会变成“某个 agent 批了人的 Work”；如果把所有 agent 都当 service，又无法表达 PM 对子 Work 的合法控制。actor 链与衰减 capability 能把“谁发起、谁执行、谁批准”分开，并让 PM 在授权范围内动态用人。
- **依据**：[12]（bot 与 person 分开、轮换 key 仍是同一 bot、机器只能建 system thread）；[19]（hub 盖章 agent_id、不可就地改）；[21]（service account 作为 run_as user）；[26]（act/may_act）；[27]（attenuation）；[28][29]（收窄与 plan/exec 分离）；[15][17]（owner-only 高危动作、source-control 只允许 user session 改 owner）。
- **反面证据与应对**：capability 增加实现与每次调用校验成本；Progent/CaMeL 是研究原型，Macaroons 的 470µs 是端到端新增延迟而非 Kiana 实测（[27][28][29]）；过度细的 capability 会让 PM 无法动态组队。应对：v1 只在“跨主体或跨 Work”的动作上签发 capability，同一 principal + 同一 client 的普通动作走会话认证；capability 在工具执行前与审批前两处校验；PM 对自己 Work 的子任务默认有 control，只有扩权/跨 Work/改预算才升级审批；用确定性测试证明子 capability 不能扩大。
- **被否决的备选**：
  - 只用角色表（owner/member/worker）：否决。无法表达“PM 只对某个 Work 的某个子任务有 control、到 18:00 失效、不能转批”。
  - 把 agent 当 person：否决。审批、预算、证据会把 agent 误记成人；agent 被攻破就等于人被盗。
  - 所有动作都签发 capability：否决。实现与延迟成本过高，且大部分同主体动作不需要。

### D9：History ≠ authority；撤销/转移/删除不改写历史归属，读历史不恢复执行权

- **决策**：读取旧 Work、旧 Run、旧证据只返回历史视图（带原始 `owner_principal_id`/`attributed_principal_id`/时间），不产生任何 live capability；撤销 link、撤销 grant、转移 owner、改变 tenant、删除 principal 都不重写历史归属字段。删除 principal 写 tombstone（`status=deleted`、显示名按保留策略脱敏或加密销毁），链接关闭；其拥有的 Work 在继续写之前必须 transfer 或 break-glass。Work 删除是软删事件，证据与审计按 15 的 retention 保留。任何“从历史恢复”只恢复内容，不恢复 token、approval、capability、预算余额。
- **理由**：Q2/Q3 要求历史 Work 归属稳定；Q4 要求防止旧入口用历史身份复活权限。Mastra 的“revocation 后 billing scope 保留，但 history never restores run authority”（[16]）直接支持这条边界。若删除/撤销时改写历史 owner，证据链断裂，审计无法回答“当时是谁批准的”。
- **依据**：[16]（history ≠ run authority）；[17]（owner change 后旧 run 不继承）；[35]（哈希链审计）；[36]（PROV-O 归属不可随意改）；[13][14]（私有复制而非原地升权）。
- **反面证据与应对**：PII 删除/被遗忘权与“不可篡改审计”冲突；被删除 principal 的 Work 可能变成孤儿。应对：对 PII 做 crypto-shredding（删密钥，保留 ID/哈希/事件），按 tenant retention 配置保留最小集；owner 删除前提示先 transfer；孤儿 Work 由 tenant owner 走 break-glass 接管并审计；导出时按 15 脱敏。没有找到“principal 删除 + 不可篡改审计”的标准实践（附录 U7），因此 v1 必须保守：默认保留 ID 与事件，只脱敏内容字段。
- **被否决的备选**：
  - 撤销即删除历史：否决。审计断裂，证据无法复核，且会破坏“旧 Run 晚到只作历史”的语义。
  - 读历史恢复权限：否决。等于给旧 token/旧入口永久后门；Mastra 的边界明确相反（[16]）。
  - 删除 principal 时级联删除其 Work：否决。其他人的证据、验收、预算记录会被一起破坏；应先 transfer/归档。

### D10：身份/归属事件 append-only + 哈希链；新 crate `kiana-identity`；热路径读快照

- **决策**：新增 crate `crates/kiana-identity`，负责 principal/tenant/membership/identity_link/client/grant 的类型、存储、查询、授权求值与事件。事件日志 append-only JSONL（按 install/tenant 分文件），每条事件含 `seq`、`tenant_id`、`kind`、`actor_principal_id`、`subject_principal_id?`、`work_uid?`、`payload_hash`、`prev_hash`、`mac`、`created_at_ms`；启动时校验链，周期性 checkpoint 保存 head hash。`WorkHeader.identity_event_seq` 记录该 Work 消费到的事件序号，用于恢复与 as-of。**权威划分**：principal/tenant/link/client/grant 的当前状态以 identity store 为准；Work 的当前 owner/visibility 以 Work 账本为准；事件日志是两者的追加审计与恢复依据，不是热路径授权来源。授权热路径读内存快照 + WorkHeader，不逐次扫日志。只有低频身份/归属变更写事件，Run 的工具调用/消息不进入该日志。
- **理由**：Q2/Q3/Q5 需要回答“谁在何时改了归属、当时依据是什么”，并支持迁移回滚与测试重放。Work 账本按会话存储（[2] L40），identity 是 install 级，两者不在同一存储域，无法用一个数据库事务覆盖；事件日志提供跨存储的因果顺序。哈希链让篡改可检测（[35]），PROV-O 提供归属词汇（[36]）。
- **依据**：[35]（tamper-evident log）；[36]（PROV-O）；[4][5]（durable store/continuity 的目录与锁约定）；[23]（zookie/一致性 token 的类比）；[2]（Work 账本按 SESSION 存储）。
- **反面证据与应对**：额外写放大与失败面；单机哈希链不能抵抗 root 或同盘重写；identity 与 Work 两套存储可能不一致。应对：事件只在低频变更写，热路径不写；checkpoint 定期备份，威胁模型声明不防 root；迁移/转移采用“事件 intent → Work 事务 → 事件 committed”的顺序，启动时若发现 intent 无 committed，按 WorkHeader 的实际值补 committed 或标记待人工修复；`identity_event_seq` 单调，拒绝回退。Zanzibar 的全球 tuple store 成本（[23]）说明不应首期上完整 ReBAC，grant 表 + 快照足够。
- **被否决的备选**：
  - 只改 WorkHeader、不写事件：否决。无法回答“谁在何时把 Work 转给了谁”，也无法做迁移回滚与审计。
  - 直接上完整 Zanzibar tuple store：否决。首期没有跨区/全球规模需求，tuple 求值与一致性成本未测；grant 表可后续演进。
  - identity 与 Work 状态同库同事务：否决。Work 在会话存储域（[2] L40），identity 是 install 级；强行合并会破坏 02 的存储边界，代价远大于事件补偿。

### D11：首期单用户必须先落盘 principal/tenant/visibility/epoch；一次 v1→v2 迁移，不从 auth.json 猜历史

- **决策**：安装时在 `<agent_dir>/identity/install.json` 写入 `install_id`、`local_principal_id`、`local_tenant_id`（可用 `KIANA_IDENTITY_DIR` 覆盖目录，权限 0700）。`kiana.work_records` v1→v2 一次性迁移：所有现有 Work 映射到 `local_principal_id`/`local_tenant_id`，`visibility=private`，`owner_epoch=1`，`identity_event_seq=baseline`，`created_by_principal_id=local_principal_id` 并附 `migration_unattributed=true`；**不**从 `auth.json`、GitHub login、邮箱或 `created_by` 角色反推历史人类身份。迁移写 baseline 事件、保留 v1 备份、提供 dry-run 与回滚；序列化全部走 `kiana-json`（键序、数字、转义字节稳定），用 insta golden fixture 锁定。`/work create` 返回 `(workUid, ownerPrincipalId, ownerConversationId, tenantId, workId)`；`WorkReference` 增加 `owner_principal_id`、`tenant_id`、`owner_epoch`、`visibility`。
- **理由**：Q5 要求“首期若只做单用户，哪些字段必须先落盘并进入迁移”。如果首期不落 tenant/visibility/epoch，等做共享工作区时要对全部 Work 做第二次迁移；预算、证据、审批也需要这些键才能正确归属。历史 Work 的创建者信息只有角色字符串（`created_by` 为 user/delegate/migration/fork/import，[2]），无法可靠还原到某个 provider account，因此只能标“本地 principal + 未归属”，不能编造。
- **依据**：[1] §11（2026-11-11 `4834cce` 的实现状态：owner 单一写权已实现，fork_reference/import 未实现）；[2] 约 L980-L1025（`created_by` 角色）、L40（账本按 SESSION）；[4][5]（状态目录/锁/恢复约定）；[21]（预算按 user/org 的键）。
- **反面证据与应对**：首期单用户加 tenant/visibility 像过度设计，增加审查面与迁移风险；历史 Work 无法知道真实创建者。应对：字段由 `kiana-identity` 统一映射与校验，UI 默认不暴露 tenant/principal（只在 `/work status --json` 和诊断中显示）；单用户默认值不改变现有 `/work` 命令行为；迁移提供 dry-run、计数报告、备份与回滚，任何一条失败则整体不提交；迁移后 `created_by_principal_id` 明确标 `migration_unattributed`，后续可人工 claim，不静默当成事实。
- **被否决的备选**：
  - 首期不落 tenant/visibility，等做多用户再迁：否决。第二次迁移会同时改 Work、预算、证据、审批，风险和成本更高；Q5 明确要求现在决定。
  - principal 只放内存/进程上下文：否决。重启即丢，Work 没有稳定归属；多入口无法共享。
  - 从 auth.json/GitHub login 推断历史 owner：否决。auth 只代表当前登录，不代表 Work 创建者；GitHub login 可回收（[43]），会把 Work 错配给他人。

### D12：审批规则绑定 approver principal；跨主体不复用 AllowAlways；共享前先判可见性并脱敏

- **决策**：`AllowAlways`/项目规则记录 `approver_principal_id`、`client_id`、`work_scope`、`created_at_ms`、`identity_event_seq`；规则只对同一 principal 生效。同一 principal 的不同入口可以复用规则（人还是同一个人），但审批记录仍写入口；agent/service principal 不能消费 person 的 AllowAlways。仓库内 `.kiana/settings.local.json` / `.kiana/settings.json` 的规则若 effective principal 不同，或文件属主与当前 OS 用户不同，降级为 Ask。审批记录增加 principal/client/credential/actor chain。共享 repo/目录不授予 Work 可见性。`/share` 与 artifact 上传前必须检查 `read`/`administer`、确认 Work 可见性，并剥离凭据、私有 Work 证据、浏览器状态；默认不分享 Work 证据，除非 owner 显式选择。v1 所有规则盖 `local_principal_id`。
- **理由**：Q4 要求防止一个入口以另一个入口身份审批；对话记录 L895 已经指出“多会话同线程共享权限检查器存在覆盖风险”。现状审批记录没有 principal/client（[6]），AllowAlways 的 Local/Project scope 直接写共享文件（[7]），共享仓库的另一个 OS 用户或另一个主体可能继承规则。Open SWE 在分享前会删除 browser 状态并失效缓存的 GitHub token（[14]），Mastra 只允许 user session 改 owner（[17]），都说明“分享/审批要按主体和来源收紧”。
- **依据**：[6]（ApprovalRecord 无 principal/client）；[7]（ApprovalScope Local/Project、AllowAlways）；[10]（`/share` 以 organization 可见性上传完整会话）；[14]（分享前剥离状态与 token）；[17]（只有 user session 能改 owner）；[45]（默认开放事故）；[46]（有读权仍可能被注入外泄）。
- **反面证据与应对**：绑定 principal 会让“同一台机器上换一个入口就要重新 Allow”的体验变差；现有用户已经习惯项目级 AllowAlways。应对：同一 principal 跨入口复用规则，只有主体不同才 Ask；tenant 级共享规则必须由 `administer` 显式创建并写审计；迁移时把旧规则标为 local principal，首次在其他主体上命中时提示“此规则属于另一个主体，已降级为 Ask”；为常用只读命令提供“仅本 Work/本会话”的快捷规则，减少打扰。
- **被否决的备选**：
  - 全局 AllowAlways，不区分 principal：否决。共享仓库/多入口下等于把一个人的批准借给另一个人；对话记录 L895 的风险会直接落地。
  - 每次审批都 Ask：否决。会显著增加打扰，违背“同一助手体感”；规则绑定主体已经能解决大部分越权。
  - 把审批规则写进 WorkHeader：否决。规则跨 Work、跨 Run 复用，写进 Work 会导致每个 Work 重复存储且转移时语义混乱；规则应在 identity/approval 层。

### D13：identity link 与 provider credential 分离；凭据按 principal/provider/link 作用域，删除 link 即撤销

- **决策**：`IdentityLink` 只存 `(provider, issuer, subject)`、快照、assurance、有效期，不存 access/refresh token。provider 凭据由 `kiana-ai` 的 credential store 以 `(principal_id, provider, link_id)` 为作用域存取；删除/关闭 link 时同步撤销或删除对应 credential，清除 credential 不删除 link（身份仍可保留为历史）。daemon/agent 只能使用当前 `subject_principal_id` 作用域内的 credential；为另一个 principal 代跑必须走 D8 的 run_as + delegation，并记录 credential 使用事件。v1 每个 principal 每个 provider 最多一条 active credential；多账号以后在同一接口下扩展。
- **理由**：Q4 要求“凭据与作用域如何隔离”。现状 credential store 只按 `Provider.id` 存一条（[9]），没有 principal/client 维度；如果两个人/两个入口共用一个 provider token，就无法审计“谁用了哪份凭据”，也无法在解绑时准确撤销。Codex 的 `login_owner_id`/`oauth_provenance` 说明登录代次与来源必须记录（[22]）；Mastra 的 credentialScope 区分 run/session（[16]）。
- **依据**：[9]（InMemoryCredentialStore 按 Provider.id、per-provider mutex、无 principal 维度）；[16]（credentialScope run/session、撤销后 billing scope）；[21]（service account 作为 run_as）；[22]（login_owner_id、oauth_provenance）。
- **反面证据与应对**：按 principal 作用域会让“同一台机器切换账号”变复杂；单用户单 provider 多账号的需求真实存在。应对：v1 只支持每 principal 每 provider 一条 credential，接口保留 `link_id`；多账号作为后续扩展，不改变存储键的形状；迁移时把现有全局 credential 归到 local principal 的 link（若没有 link，创建 `local` provider 的 link 并标低保障）。另一个反面是删除 link 会中断正在运行的任务；应对：撤销前先中止/挂起依赖该 credential 的 Run，或让任务失败并可恢复，不能静默换用另一个账号的 token。
- **被否决的备选**：
  - 把 token 放进 IdentityLink：否决。身份记录会被高频读取/导出，token 泄漏面变大；身份与凭据的生命周期也不同。
  - credential store 保持全局、不按 principal：否决。多人/多入口下无法隔离与审计，删除一个人的账号会误伤另一个人的任务。
  - 每个 client 单独存一份 provider token：否决。token 数量爆炸、刷新复杂；client 应使用 principal 的 credential，只记录使用事件。

## 数据结构与接口草图（Rust 风格伪代码即可）

```rust
// crates/kiana-identity/src/lib.rs（建议新增 crate；不依赖 kiana-session）
// 所有写入磁盘/进入协议流的 JSON 必须走 kiana-json（stringify / format_js_number / sort_js_keys）。

pub type PrincipalId = String; // 不透明；生成用 UUIDv7，若 workspace uuid 未启用 v7 则用 v4 + created_at_ms
pub type TenantId = String;
pub type ClientId = String;

pub enum PrincipalKind { Person, Agent, Service, System }

pub enum PrincipalStatus { Active, Suspended, Deleted }

pub struct Principal {
    pub principal_id: PrincipalId,
    pub tenant_id: TenantId,
    pub kind: PrincipalKind,
    pub display_name: String,
    pub status: PrincipalStatus,
    pub merged_into: Option<PrincipalId>, // 合并别名；不重写历史 Work
    pub created_at_ms: i64,
}

pub enum TenantKind { Personal, Shared }

pub struct Tenant {
    pub tenant_id: TenantId,
    pub kind: TenantKind,
    pub name: String,
    pub created_at_ms: i64,
}

pub enum MembershipRole { Owner, Member }

pub struct Membership {
    pub tenant_id: TenantId,
    pub principal_id: PrincipalId,
    pub role: MembershipRole,
    pub valid_from_ms: i64,
    pub valid_to_ms: Option<i64>, // None = 当前有效；关闭区间不删除
}

pub enum Provider { GitHub, Slack, Google, Email, Local, Other(String) }

pub enum Assurance { Verified, Unverified } // 自建 IdP/无稳定 subject = Unverified

pub struct IdentityLink {
    pub link_id: String,
    pub principal_id: PrincipalId,
    pub provider: Provider,
    pub issuer: String,
    pub subject: String,          // Slack 存 "team_id:user_id"
    pub login_snapshot: Option<String>,
    pub email_snapshot: Option<String>,
    pub assurance: Assurance,
    pub valid_from_ms: i64,
    pub valid_to_ms: Option<i64>,
    pub proof_kind: Option<String>, // oidc_nonce / provider_session / admin_break_glass
}

pub enum ClientKind { Tui, Desktop, Headless, DaemonRpc, Extension, Test }

pub struct Client {
    pub client_id: ClientId,
    pub kind: ClientKind,
    pub principal_id: PrincipalId,
    pub tenant_id: TenantId,
    pub secret_hash: String,
    pub scopes: BTreeSet<Capability>,
    pub created_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
}

pub enum Visibility { Private, Tenant } // 未知/缺失一律 Private

pub enum Capability { Read, Control, Administer }

pub enum Action {
    Read, List, Search, Export,
    Prompt, Approve, Abort, Resume, RunTool,
    SetVisibility, TransferOwner, DeleteWork,
    Grant, RevokeGrant, AddMember, TopUpBudget, SwitchModel,
}

pub struct WorkIdentity { // WorkHeader 内的快照，不单独落盘
    pub work_uid: String,
    pub tenant_id: TenantId,
    pub owner_principal_id: PrincipalId,
    pub created_by_principal_id: PrincipalId,
    pub visibility: Visibility,
    pub owner_epoch: u64,
    pub identity_event_seq: u64,
}

pub struct Grant {
    pub grant_id: String,
    pub work_uid: String,
    pub tenant_id: TenantId,
    pub grantee: Grantee,
    pub actions: BTreeSet<Action>,
    pub expires_at_ms: Option<i64>,
    pub issued_by: PrincipalId,
    pub identity_event_seq: u64,
}

pub enum Grantee { Principal(PrincipalId), TenantMembers(TenantId) }

pub struct InstallIdentity {
    pub install_id: String,
    pub local_principal_id: PrincipalId,
    pub local_tenant_id: TenantId,
    pub created_at_ms: i64,
}

pub struct RequestCtx {
    pub principal_id: PrincipalId, // 来自认证上下文，不接受请求体覆盖
    pub tenant_id: TenantId,
    pub client_id: ClientId,
    pub credential_id: String,
    pub actor_chain: Vec<PrincipalId>,
    pub request_id: String,
}

pub struct AccessDecision {
    pub allowed: bool,
    pub effective: BTreeSet<Capability>,
    pub reason: DenyReason, // 只进诊断日志；对外统一 NotFound
}

pub enum DenyReason {
    UnknownClient, RevokedClient, InactivePrincipal,
    NotMember, PrivateWork, NoGrant, MissingCapability,
    StaleEpoch, CrossTenant, LastOwner,
}

pub enum IdentityError {
    NotFound, Unauthorized, Conflict, StaleEpoch,
    CrossTenant, LastOwner, ProviderConflict, InvalidTarget,
}

pub trait IdentityStore {
    fn install(&self) -> &InstallIdentity;
    fn principal(&self, id: &str) -> Result<Principal, IdentityError>;
    fn resolve_link(&self, provider: &Provider, issuer: &str, subject: &str)
        -> Result<Option<IdentityLink>, IdentityError>;
    fn membership(&self, tenant: &str, principal: &str)
        -> Result<Option<Membership>, IdentityError>;
    fn effective_access(&self, ctx: &RequestCtx, work: &WorkIdentity, action: Action)
        -> Result<AccessDecision, IdentityError>;
    fn append_event(&self, draft: IdentityEventDraft)
        -> Result<IdentityEvent, IdentityError>;
    fn verify_chain(&self) -> Result<ChainStatus, IdentityError>;
}
```

Work 账本的字段扩展（与 02-work-ledger 共用同一次 v1→v2 迁移，避免两次迁移）：

```rust
// crates/kiana-session/src/subagent/work_store.rs（现有 WorkHeader 约 L980-L1025）
pub struct WorkHeaderV2 {
    // 现有字段保持不变
    pub work_uid: String,
    pub work_id: i64,
    pub conversation_id: String,
    pub owner_conversation_id: String, // 唯一写位置，不再是归属本身
    pub created_by: String,            // 角色字符串，保留作来源标记
    // v2 新增（全部必填；缺失/未知按 private，迁移拒绝空值）
    pub tenant_id: String,
    pub owner_principal_id: String,
    pub created_by_principal_id: String,
    pub visibility: Visibility,
    pub owner_epoch: u64,
    pub identity_event_seq: u64,
    pub migration_unattributed: bool,
}

pub struct WorkReference {
    pub source_work_uid: String,
    pub owner_conversation_id: String,
    pub owner_principal_id: String,
    pub tenant_id: String,
    pub revision: u64,
    pub owner_epoch: u64,
    pub visibility: Visibility,
}
```

Work 上下文投影（`work_context.rs` 的 `WorkScopeHeader`，现约 L458-L469）：

```rust
pub struct WorkScopeHeader {
    pub work_id: i64,
    pub work_uid: String,
    pub owner_conversation_id: String,
    pub owner_principal_id: String,
    pub tenant_id: String,
    pub viewer_access: ViewerAccess, // owner | tenant_read | granted
    pub detached: bool,
    pub created_by: String,
}

pub enum ViewerAccess { Owner, TenantRead, Granted }
```

审批记录扩展（`approval_broker.rs` + `kiana-permissions/src/approval.rs`）：

```rust
pub struct ApprovalRecordV2 {
    // 现有字段：approval_id、work_uid、work_id、run_id、tool_call_id、tool、
    // prompt、reason、args_digest、resource_scope、policy_version、
    // profile_hash、permission_mode、created_at_ms、expires_at_ms
    pub principal_id: String,   // 审批所属主体
    pub client_id: String,      // 从哪个入口
    pub credential_id: String,  // 用哪份凭据
    pub actor_chain: Vec<String>,
}

pub struct AlwaysAllowRule {
    pub rule_id: String,
    pub approver_principal_id: String,
    pub client_id: String,
    pub scope: ApprovalScope,        // Session | Local | Project
    pub work_scope: Option<String>,  // None = 该 principal 的默认范围
    pub created_at_ms: i64,
    pub identity_event_seq: u64,
}
```

授权求值伪代码：

```rust
fn authorize(ctx: &RequestCtx, work: &WorkIdentity, action: Action, store: &dyn IdentityStore)
    -> Result<(), IdentityError>
{
    let client = store.client(&ctx.client_id)?;
    if client.revoked_at_ms.is_some() { return Err(IdentityError::Unauthorized); }
    let principal = store.principal(&ctx.principal_id)?;
    if principal.status != PrincipalStatus::Active { return Err(IdentityError::Unauthorized); }
    if principal.tenant_id != work.tenant_id { return Err(IdentityError::NotFound); }

    let caps = match work.visibility {
        Visibility::Private => if ctx.principal_id == work.owner_principal_id {
            owner_caps()
        } else {
            granted_caps(store, ctx, work, action)?
        },
        Visibility::Tenant => {
            if store.membership(&work.tenant_id, &ctx.principal_id)?.is_some() {
                if ctx.principal_id == work.owner_principal_id { owner_caps() }
                else { granted_caps(store, ctx, work, action)? .with_read() }
            } else {
                return Err(IdentityError::NotFound);
            }
        }
    };
    if !caps.allows(action) { return Err(IdentityError::NotFound); }
    Ok(())
}
```

Owner transfer 的顺序（由 02 的 WorkLedger 执行，identity 负责目标校验与事件）：

```text
transfer_owner(req):
  1. store.effective_access(req.actor_ctx, work, TransferOwner)?  // 仅 owner/administer
  2. if req.expected_owner_epoch != work.owner_epoch -> Err(StaleEpoch)      // CAS
  3. if req.expected_work_revision != work.revision -> Err(Conflict)
  4. if target.tenant_id != work.tenant_id -> Err(CrossTenant)              // 跨 tenant 只 fork
  5. if target.status != Active || !membership(target, work.tenant_id) -> Err(InvalidTarget)
  6. ledger.stop_accepting_writes(work.work_uid)
  7. ledger.abort_active_run(work.work_uid, timeout=10s)?                    // 停不下来就拒绝
  8. approvals.invalidate_pending(work.work_uid, reason = SupersededByOwnerTransfer)
  9. context.invalidate_live(work.work_uid)
 10. identity.append_event(TransferIntent { .. })
 11. ledger.commit_owner(work.work_uid, target, new_epoch = work.owner_epoch + 1)
 12. identity.append_event(TransferCommitted { .. })  // 带 committed header hash
```

可见性两阶段：

```text
set_visibility(work, Private):   // 收紧
  1. append_event(VisibilityIntent { target: Private })
  2. search_index.remove(work.work_uid); cache.evict(work.work_uid); share_links.revoke(work.work_uid)
  3. ledger.update_visibility(work.work_uid, Private, expected_epoch)
  4. append_event(VisibilityCommitted)

set_visibility(work, Tenant):    // 放宽
  1. append_event(VisibilityIntent { target: Tenant })
  2. ledger.update_visibility(work.work_uid, Tenant, expected_epoch)
  3. search_index.add(work.work_uid, tenant_id)
  4. append_event(VisibilityCommitted)
```

迁移：

```rust
fn migrate_work_v1_to_v2(v1: WorkV1, install: &InstallIdentity) -> WorkV2 {
    WorkV2 {
        tenant_id: install.local_tenant_id.clone(),
        owner_principal_id: install.local_principal_id.clone(),
        created_by_principal_id: install.local_principal_id.clone(),
        visibility: Visibility::Private,
        owner_epoch: 1,
        identity_event_seq: 0, // baseline 事件追加后回填
        migration_unattributed: true,
        ..v1.into()
    }
}
```

## 与其他模块的接口

| 模块 | 方向 | 契约 | 冲突/裁决 |
|---|---|---|---|
| 02-work-ledger | 本模块 → 02 | 提供 `WorkIdentity` 快照、transfer 目标校验、`TransferIntent/Committed` 事件；`WorkReference` 增加 principal/tenant/visibility；`/work create` 返回 `ownerPrincipalId`/`tenantId` | 02 的 D6 写“只有 ClaimOwner 提升 epoch”；本模块要求 **TransferOwner 也提升 epoch**。裁决：`owner_epoch` 是写代次，`ClaimOwner`（同 principal 换 writer）与 `TransferOwner`（换 principal）都提升，两者都必须走 02 的 WorkLedger API；identity 只做目标校验与事件，不直接改 WorkHeader |
| 02-work-ledger | 02 → 本模块 | 提供 `owner_conversation_id`、`owner_epoch`、`revision`、`identity_event_seq` 作为授权输入；transfer 失败时返回冲突码 | 02 负责 Work 状态与 fencing；本模块不复制状态机，不自行写 header |
| 03-conversation-focus | 本模块 → 03 | focus custom entry 增加 `principal_id`/`tenant_id`；多端只同步同一 principal 的视图；`viewer_access` 随投影下发 | 03 的“多端共享 Work 状态”不等于“跨 principal 共享”；跨 principal 必须 grant/transfer；焦点里的 principal 不匹配时标 detached，不静默回落 |
| 04-human-attention | 本模块 → 04 | 系统唤醒使用固定 `system:attention` principal（kind=System），不能冒充 person；审批不参与 first-wins | 04 的注意力事件可以触发人，但不能代人行权；`system:attention` 没有 `administer` |
| 05-pm-orchestrator | 本模块 ↔ 05 | Run 记 `initiating_principal_id`（用户）、`subject_principal_id`（PM/Worker）、`actor_chain`；PM 不能批准自己的 Run，Verifier 对作者盲化 | 05 的“PM 只思考指挥”与 D6 一致：PM 在自己 Work 上有 control，在子 Work 上受 delegation 收窄；不得自我验收 |
| 07-worker-delegation | 本模块 → 07 | 子 Work 默认继承 root owner principal，`executor_principal_id` 记 agent；只有 service/agent 自主发起且不需要用户可见时才以 agent 为 owner，并在 root 交付物表登记；capability 逐级衰减 | 07 的“任务归属以 root Work 交付物表为权威”保留；agent-owned 子 Work 不改变 root 的验收与证据归属 |
| 11-budget-governor | 本模块 → 11 | 预算树用 `tenant_id → principal_id(user) → work_uid → run_id`；transfer 不移动已花费，新花费记新 owner；agent-owned 子 Work 通过 `budget_parent_work_uid` 挂回 root，不新开 user 节点；TopUp 需要 `administer` | 11 的 D2/D6/D14 以这些键为准；预算余额不写进 WorkHeader，仍由 11 的追加事件/快照维护 |
| 12-context-compiler | 本模块 → 12 | `<work-context>` 只下发 `viewerAccess`（owner/tenant_read/granted），不下发其他 principal 的 ID/名称；Work 内容仍是 data，不升级为 system 指令 | 12 的“用户数据不能升级为 system 指令”与本模块一致；可见性通过不代表内容安全，注入防护仍由 12 负责 |
| 14-workspace-environment | 本模块 ↔ 14 | workspace 身份（revision/digest）与 principal 分离；共享 workspace 不自动授予 Work 可见性；目录 ACL 不等于 Work ACL | 14 的 WorkspaceRevision 仍由 14 定义；本模块只用 `workspace_id` 作环境归属，不把它当 tenant |
| 15-receipt-evidence | 本模块 → 15 | 证据记录 `attributed_principal_id`（谁产生）与 `owned_by_principal_id`（Work 归属）；transfer/merge/delete 不改写 attributed；证据访问走 Work 授权；导出按 15 脱敏 | 15 的 D3/D4/D9 保留；本模块不存证据内容，只提供主体与访问判定 |
| approval-center / kiana-permissions | 本模块 ↔ approval-center | 审批记录加 principal/client/credential；AllowAlways 规则绑定 approver principal；规则匹配输入含 tenant/work/client；未授权统一 NotFound | approval-center 仍拥有 Allow/Deny/Ask 的最终判定；本模块只提供主体与能力，不替它做规则匹配 |
| kiana-ai / kiana-config | 本模块 → kiana-ai | credential 作用域键为 `(principal_id, provider, link_id)`；删除 link 撤销 credential；provider token 不进 identity | 现有凭证按 provider 一条（[9]），迁移到本地 principal 的 link；多账号以后扩展，不改接口形状 |
| kiana-host / desktop | 本模块 → kiana-host | 启动时注册 client、通过 env/FD 或 0600 文件拿 token；禁止在 RPC body 里传 principal/tenant/owner；断线重连重新校验 client 撤销状态 | 03 负责多端视图；本模块只负责入口身份与授权 |
| daemon / RPC | 本模块 → daemon | `/api/*` 必须过 client token 中间件；`/healthz` 匿名；UDS 0600 + peer uid；TCP 需显式监听 + TLS/loopback + 注册 token | 现有 `--serve-token` 迁为 legacy client，降权并提示；不保留“一个 token 全权”的兼容路径 |
| 22-eval-and-gates | 本模块 → 22 | 运行身份全栈哈希包含 `install_id`、`principal_id`、`tenant_id`、`client_id`、lease/owner_epoch；三臂对照必须用不同 client token | 22 的 gate-record/v2 需要这些字段，否则不同入口/不同主体的结果不可比 |

## Kiana 现状差距与落地切入点

| 现状 | 证据 | 差距/后果 | 落地切入点 |
|---|---|---|---|
| `WorkHeader` 只有 `work_uid`、`work_id`、`conversation_id`、`owner_conversation_id`、`reference_only`、`forked_from`、`created_by`（角色）、`detached`、`runs` 等 | [2] 约 L980-L1025 | 没有 `owner_principal_id`/`tenant_id`/`visibility`/`owner_epoch`；审批、预算、证据无法回答“算谁的” | `crates/kiana-session/src/subagent/work_store.rs` 扩展 header，`kiana-identity` 提供类型与迁移 |
| `kiana.work_records` 文档按 `DocumentSemantics::SESSION` 存储 | [2] 约 L40 | Work 账本在会话存储域；identity 是 install 级；不可能用单库事务覆盖 | 事件日志 + `identity_event_seq` 补偿；Work 数据可达仍走 02 的 owner 服务/registry |
| 唯一写权是 `owner_conversation_id`；`is_writable_by` 只比 conversation | [2] L1099-L1100；WORK-DOMAIN-MODEL §7 | 没有 principal 维度；同一会话可以被不同登录/入口复用；跨会话继续没有主体锚点 | 写路径同时校验 owner principal + conversation + epoch；迁移全部旧 Work 到 local principal |
| `WorkScopeHeader` 只有 `work_id`/`work_uid`/`owner_conversation_id`/`detached`/`created_by` | [3] 约 L458-L469 | 上下文投影不知道 viewer 是 owner 还是 tenant reader，也无法隐藏其他主体 | 增加 `owner_principal_id`/`tenant_id`/`viewer_access`；只下发访问模式，不下发其他主体 |
| `created_by` 是 user/delegate/migration/fork/import 角色字符串 | [2] 约 L980-L1025 | 不是可认证主体，不能直接当 owner/approver；历史 Work 无法还原真人 | 新增 `created_by_principal_id`；旧数据标 `migration_unattributed`，不猜 auth.json |
| 审批记录无 principal/client/credential；`ApprovalScope` 的 Local/Project 直接写共享 settings 文件 | [6]；[7] | 一个入口/一个主体可以把 AllowAlways 借给另一个；共享仓库的另一个 OS 用户可能继承 | `approval_broker` + `kiana-permissions` 增加 principal/client 字段；规则绑定 approver principal；跨主体降级 Ask |
| daemon 使用全局 bearer：从 `--serve-token` 取或自动生成，打印到 stderr；无 client/principal 维度 | [8]（app.rs 约 L2933/L2963/L2993；args.rs L250/L690） | 任何拿到 token 的本地进程可冒充人类审批、转移 Work、读私有证据 | `kiana-coding-agent` 增加 client registry + 认证中间件；legacy token 降权；TUI/desktop/headless 各自注册 |
| provider credential 按 `Provider.id` 一条，无 principal/client 维度 | [9] | 无法审计“谁用了哪份 token”，解绑无法精确撤销；多人共机时串号 | `kiana-ai` credential store 增加 `(principal_id, provider, link_id)` 作用域；identity 只存 link |
| `/share` 以 `visibility=organization` 上传完整分支 JSONL/HTML，或用 `gh gist --public=false`；未检查 Work 可见性，未剥离 Work 证据/凭据 | [10] | 私有 Work 的证据可能被整体外传；组织可见不等于 owner 同意 | `kiana-interactive` 分享前走 identity 授权 + 脱敏；默认不分享 Work 证据；记录分享事件 |
| 没有身份/归属事件日志；continuity 只有 executions/checkpoints/background/work 子目录 | [5] | 无法回答“谁在何时改了 owner/可见性”，迁移不可回放 | `crates/kiana-identity` 新增 `identity/` 目录与 append-only 事件；checkpoint + 0600 |
| 没有 tenant、成员、client、grant、transfer 的任何模型 | [2][3][6][7][9] 均无对应字段 | 共享工作区、同机多用户、跨入口审批、Work 交接都缺模型 | 按 D1-D13 分阶段落地；identity 为唯一新 crate，其余模块消费 |

**落地切入点与顺序**

1. **P0（新 crate）**：创建 `crates/kiana-identity/`，只放类型、`InstallIdentity`、JSONL 事件存储、`Authorizer`、`verify_chain` 与单元测试。依赖只允许 `serde`、`uuid`、`kiana-json` 与 workspace 已有哈希实现；不得依赖 `kiana-session`。新增 crate 需要同步 `ARCHITECTURE.md` 附录 A 与 `Cargo.toml` 精确 pin，不升级现有依赖。
2. **P1（Work 账本迁移）**：在 `crates/kiana-session/src/subagent/work_store.rs` 做 `kiana.work_records` v1→v2 迁移（与 02 的 owner/epoch 字段合并为一次迁移），扩展 `WorkHeader`/`WorkReference`；`work_context.rs` 扩展 `WorkScopeHeader`；`/work create|status|use` 返回/显示新 ID。迁移必须 dry-run、备份、计数、回滚，golden fixture 用 insta。
3. **P2（授权执行）**：在 session 读取路径、`/work list|search`、`/share` 入口接入 `Authorizer`；未授权统一 NotFound；列表/搜索源头过滤；可见性变更两阶段。先在 `kiana-session` 与 `kiana-interactive` 做，避免 daemon 先暴露。
4. **P3（入口与审批）**：`kiana-coding-agent` 增加 client registry + daemon 认证中间件；`kiana-session/src/approval_broker.rs` 与 `kiana-permissions/src/approval.rs` 增加 principal/client 字段与规则绑定；`kiana-ai` credential store 增加作用域。真实入口 E2E：TUI/desktop/headless 各自 token，互相不能审批。
5. **P4（转移/可见性/审计）**：`/work transfer`、`/work visibility`、`/tenant`、`kiana identity explain/audit`；break-glass 走审批；事件导出与 as-of 查询。
6. **P5（委派与预算/证据）**：与 07 的 delegation、11 的预算树、15 的证据归属对接；capability 链只在跨主体动作启用；22 的 run identity hash 纳入 principal/client/tenant。

**不做什么**：不把 principal 写进 `kiana-json` 之外的序列化；不把 provider token 放进 identity；不在 v1 实现多 OS 用户共享 daemon；不把文件目录 ACL 当 Work 可见性；不让 UI 的 capability 标志成为服务端授权依据。

## 验证与评测

### 确定性测试（全部可自动化、无外网、无 LLM 判定）

| 编号 | 场景 | 断言 |
|---|---|---|
| T1 | A 在会话 S 创建 Work，关闭 S，以 A 在 S' 打开；以 B 打开 | A 可读/control；B 得到 NotFound；B 伪造 header/principal 写被拒绝 |
| T2 | GitHub 改名后旧 login 被新人认领 | 旧 Work 仍属 A；新 login 的 B 无法读/写；`for_session` 行为与 Open SWE 一致（[11]） |
| T3 | Slack 同 user_id、不同 team_id | 生成两个不同 link/principal；Work 不互通 |
| T4 | 同 email、不同 issuer，无 proof | 不自动合并；`merge` 返回 409；有双方 proof 才合并 |
| T5 | pre-hijack：攻击者先 link 受害者 email，受害者首次登录 | 受害者不继承攻击者的 Work/grant/审批；pending link 需重新证明 |
| T6 | merge/unlink 后按时间点查询 | as-of 返回当时的 link/owner；历史 Work 的 owner 字段不变；`merged_into` 只影响解析 |
| T7 | transfer：epoch 过期、active run、pending approval、旧 owner 读、grant、预算、证据 | stale 返回 409；active run 被中止；pending approval 全部 `SupersededByOwnerTransfer`；旧 owner NotFound（除非 grant read）；证据 attributed 不变；历史花费不变、新花费记新 owner |
| T8 | private/tenant 可见性、列表/搜索/详情/导出 | 非 owner 列表 0 命中、详情 NotFound；tenant member 可 read 但不能 control；owner 可 administer |
| T9 | 可见性两阶段在 intent/committed 之间崩溃 | 恢复后最终状态正确；private Work 在任何中间点都不可被搜索命中 |
| T10 | TUI token 调 daemon 的 administer 接口；desktop token 冒充 headless 的 principal；请求体伪造 principal_id | 全部 401/NotFound；请求体 principal 被忽略；未注册/已撤销 client 路由前拒绝 |
| T11 | A 的 AllowAlways 被 B 命中；同 principal 不同入口命中；agent 命中 person 规则；repo settings 属主不同 | B/agent 不被自动允许（Ask）；同 principal 不同入口可复用但记录入口；属主不同降级 Ask |
| T12 | v1→v2 迁移：golden fixture、缺字段、NULL visibility、回滚 | 迁移计数一致；字节经 `kiana-json` 稳定；NULL/未知拒绝并回退；回滚后 v1 可读；`/work` 老命令行为不变 |
| T13 | delegation：子 capability 扩 action/scope/expiry；过期；owner_epoch 不匹配；PM 批自己的 Run | 扩大被拒；过期/epoch 不匹配被拒；自批被拒；子 capability 是父集子集 |
| T14 | 同机两个 OS 用户（两个 install identity） | A 的 daemon/Work 不能被 B 的进程用 B 的 token 访问；UDS 0600；agent_dir 0700 |
| T15 | `/share` 私有 Work、tenant Work、含凭据/证据 | 私有未授权阻止；tenant 需 read/administer；输出不含 token/私有证据；分享事件有 principal/client |
| T16 | 事件日志篡改、seq 缺口、回退 | 启动校验失败并拒绝写；seq 缺口拒绝；`identity_event_seq` 回退拒绝 |

### 评测指标（可证伪）

| 指标 | 定义 | 目标 | 测量方式 |
|---|---|---|---|
| M1 越权成功数 | 未授权读/写/审批/转移成功的次数 | 0 | T1-T16 + 真实入口 E2E |
| M2 跨主体审批数 | 一个 principal 消费另一个 principal 的审批/AllowAlways | 0 | T10/T11 |
| M3 transfer 正确率 | 200 组随机 transfer（含 stale epoch、active run、pending approval） | 100% 状态正确；stale 写 100% 拒绝；pending approval 100% 作废 | 属性测试 + 固定种子 |
| M4 迁移成功率 | 旧 Work 全部映射、计数一致、可回滚 | 100%；孤儿 0；golden 字节一致 | 迁移 fixture + dry-run 报告 |
| M5 授权延迟 | 内存快照求值 p50/p95（不含首次加载/事件写） | p95 ≤ 2 ms（开发机 release；超过则合并前优化或改设计） | criterion/微基准 + E2E |
| M6 合法请求误拒率 | 脚本化合法操作集被拒比例 | 0；如有，逐条记录豁免 | E2E 合法路径套件 |
| M7 审批打扰 | 每任务审批次数相对现状 | 不超过 +10% | 同一任务脚本对比 |
| M8 跨会话继续 | A 在 TUI 创建、desktop 继续同一 Work；B 尝试继续 | A 成功 100%；B 0% | 真实入口 E2E |
| M9 列表泄漏 | 非 owner 的 list/search 命中私有 Work | 0 | 属性测试 + 分页/计数检查 |
| M10 false merge/split | 合成 500 组改名/换邮箱/多 provider 场景 | false merge 0；false split ≤ 2% 且可人工修复 | 合成数据集（不声称真实分布） |
| M11 事件链完整性 | 篡改检测、checkpoint 恢复 | 100% 检出；恢复后 head 一致 | T16 + 故障注入 |
| M12 分享脱敏 | `/share` 输出中 token/私有证据残留 | 0 | 固定样本 + 扫描 |

**评测纪律**：归属/授权是确定性数据库事实，不用 LLM-as-judge 判定（[47] 的一致率不足以承担高风险结论）；所有测试用 `cargo nextest run -p kiana-identity`、`-p kiana-session`、`-p kiana-coding-agent` 与真实入口 E2E；golden 用 insta；不引入依赖网络或时间的 flaky 用例。延迟目标先在开发机记录基线，若 p95 超过 2 ms，必须优化或明确调整设计，不能悄悄放宽指标。

## 未解决风险

| 编号 | 风险 | 触发 | 影响 | 缓解 | 关联 |
|---|---|---|---|---|---|
| R1 | **身份层半实现**：字段落盘但读/写/审批路径没有全部走 `Authorizer` | 只做 P1、不做 P2/P3；或某条新写路径绕过 | 产生“看起来有 principal、实际仍越权”的假安全感；比没有更危险 | 所有入口共用同一 `Authorizer`；每条写路径必须有负向测试；CI 门禁要求越权用例 0；新增写路径必须显式映射 action | D1/D5/D6/D7 |
| R2 | 迁移误归属：旧 Work 全部记到 local principal，但安装目录被多个 OS 用户共享 | 共享 `agent_dir`、复制状态目录、旧数据来自另一台机器 | 把别人的 Work 记成本地 principal；审计失真 | install identity 首次生成后不可变；检测 agent_dir 属主/权限；迁移 dry-run + 人工确认；共享目录明确不支持 | D11 |
| R3 | transfer 跨存储崩溃：事件、WorkHeader、审批、运行停止不在一个事务 | 进程崩溃、磁盘满、审批作废失败 | 新旧 owner 同时认为拥有 Work；pending approval 被错误消费 | 固定顺序 + intent/committed + `identity_event_seq`；恢复时以 WorkHeader 为准补 committed；transfer 前检查磁盘/锁；故障注入测试 | D4/D10 |
| R4 | Work 数据可达性未解决：identity 只给 locator，跨会话/跨进程仍读不到账本 | 只落 identity、不做 02 owner 服务/03 同步 | 用户体感“身份有了但 Work 还是打不开” | 明确 P1 只解决归属与授权，P2 之后与 02/03 联调；E2E 必须覆盖 TUI→desktop 真实读取 | D1/边界 |
| R5 | 多 OS 用户共享 daemon 没有产品先例（附录 U3） | 用户把 daemon 监听在共享主机/局域网 | 一个 OS 用户可能借 token/文件读另一个人的 Work | v1 明确不支持；默认 loopback/UDS；TCP 需显式监听 + TLS；启动时检测 agent_dir 属主 | D2/D7 |
| R6 | provider 标识不稳定：GitHub 数字 id 不可变未核实（附录 U1） | 依赖 numeric id 做链接或迁移 | 改名/迁移后链接错配 | 只把 provider 返回的 subject 当不透明字符串；不自行推断 numeric id；assurance=unverified 不参与合并 | D3 |
| R7 | email proof/pre-hijack 残余 | 自建 IdP 不提供 `email_verified`/nonce；攻击者先绑定 | 账户接管或 Work 继承 | email 只作提示；合并需双方认证；pending link 不继承；低保障 provider 只做会话级链接 | D3 |
| R8 | principal 删除 vs 审计/PII（附录 U7） | 用户要求删除账号/数据 | 删除破坏证据链，或不删除违反隐私要求 | tombstone + crypto-shredding PII；保留 ID/哈希/事件；tenant retention 配置；导出脱敏；删除前提示 transfer | D9 |
| R9 | 默认 private 的产品风险 | 同事/多端用户期望默认共享 | 协作受阻、用户反复手动开可见性 | 一键显式 tenant 可见；UI 明示当前可见性；首次共享引导；用 M7/M8 监控打扰与继续成功率 | D2/D5 |
| R10 | 本地授权延迟未测（附录 U6） | 每次工具调用/审批都查 grant/事件 | 交互变慢，用户绕过或关闭 | 热路径内存快照；事件异步/低频；M5 设 p95 2 ms 门槛；超限优化或调整 | D5/D10 |
| R11 | HMAC/哈希链密钥与 root 攻击 | 同机 root、磁盘被复制、密钥与日志同目录 | 可重写历史、伪造事件 | 密钥与日志分目录、0600；checkpoint 外部备份；威胁模型声明不防 root；未来可接 OS keychain/TPM | D10 |
| R12 | 跨平台差异：UDS/flock/ACL/文件权限在 Windows/macOS 不同 | daemon/TUI 在非 Linux 平台运行 | 隔离失效或启动失败 | 平台能力探测；Windows 用 named pipe ACL；macOS 用 UDS；CI 覆盖三平台；不支持时明确降级并提示 | D7 |
| R13 | 同 OS 用户恶意软件/令牌窃取不在防护范围 | 本机已被入侵 | 可冒充人类、读私有 Work | 文档明确威胁模型；短时 token + 撤销；敏感操作二次确认；不宣称软件层能防同用户恶意进程 | D7 |
| R14 | 多设备“同一个助手”未解决：v1 每台机器一个 install principal | 用户在两台电脑登录同一 provider | 两台机器的 Work 不互通；“同一助手”体感断裂 | v1 明示 local-only；provider link 只作提示；未来账号服务/principal 合并再解决；不要用同一 login 自动合并（[43]） | D3/D11 |
| R15 | 审批体验退化：跨主体降级 Ask、legacy 规则失效 | 多入口/共享仓库升级后 | 打扰增加、用户困惑 | 同 principal 跨入口复用规则；迁移提示与 `identity explain`；M7 监控；提供“本 Work/本会话”快捷规则 | D12 |
| R16 | 没有标准 schema，未来互操作/迁移成本 | 接入外部 agent/平台 | capability/事件格式各自为政 | 事件字段固定枚举 + 版本号；capability 语义对齐 RFC 8693；导出格式版本化；不承诺跨产品兼容 | D8/D10 |

**最大风险是 R1**：身份/归属模型最容易做成“字段齐全、校验不全”。一旦 WorkHeader 有 `owner_principal_id`，但 daemon、`/share`、审批、列表搜索、budget 仍有路径只检查 `owner_conversation_id` 或什么都不检查，系统就会同时拥有“看起来安全”的叙事和真实的越权面。它比“完全没做 principal”更危险，因为测试与评审会被新字段误导。因此 P0 的 `Authorizer` 必须先于任何 UI/字段落地，并且每条写路径都要有负向测试；M1/M2 是发布硬门禁，不是“后续优化”。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

### 主引用

1. `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` §1、§7、§11、§12（work_uid 规范身份、ownerConversationId 单一写权、fork_copy/fork_reference/import、W1-W6、2026-11-11 `4834cce` 实现状态）— **已核实**（本机通读，2026-11-27）。
2. `crates/kiana-session/src/subagent/work_store.rs` 约 L40（`DocDefinition::new("kiana.work_records", 1, DocumentSemantics::SESSION)`）、约 L980-L1025（`WorkHeader` 字段）、L1099-L1100（`is_writable_by`）、约 L1410-L1460（`WorkOp::SetState` owner 校验）— **已核实**（本机抽查）。
3. `crates/kiana-session/src/work_context.rs` 约 L458-L469（`WorkScopeHeader`）、`resolve_scope` 与 `<work-context>` 投影 — **已核实**（本机读）。
4. `crates/kiana-session/src/durable_store.rs`：每会话 durable JSONL 目录、`owner.json` + `owner.lock`（flock）、`OPEN_SESSIONS` 共享 — **已核实**（本机读）。
5. `crates/kiana-session/src/continuity.rs`：状态目录 `<agent_dir>/continuity`、`executions/`/`checkpoints/`/`background/`/`work/`、`KIANA_CONTINUITY_DIR` 覆盖、权限 — **已核实**（本机读）。
6. `crates/kiana-session/src/approval_broker.rs`：`ApprovalRecord` 字段（approval_id、work_uid、work_id、run_id、tool_call_id、tool、prompt、reason、args_digest、resource_scope、policy_version、profile_hash、permission_mode、created_at_ms、expires_at_ms）、first-wins、append-only — **已核实**（本机读）。
7. `crates/kiana-permissions/src/approval.rs`：`ApprovalScope { Session, Local, Project }`、`ApprovalDecision { AllowOnce, AllowAlways { scope }, Reject }`、Local/Project 写 `.kiana/settings*.json` — **已核实**（引用核查 + 本机抽查）。
8. `crates/kiana-coding-agent/src/app.rs` 约 L2933（always bearer token，`/healthz` 例外）、L2963（取 `--serve-token` 或生成）、L2993（打印 `Bearer token` 到 stderr）；`crates/kiana-coding-agent/src/cli/args.rs` L250、L690（`serve_token` 从 argv 解析）— **已核实**（引用核查）。
9. `crates/kiana-ai/src/auth/credential_store.rs`：`InMemoryCredentialStore` 按 `Provider.id` 一条凭证、per-provider async mutex、`IndexMap` 保序 — **已核实**（本机读）。
10. `crates/kiana-interactive/src/session_share.rs`：`/share` 以 `visibility=organization` 上传 `/v1/artifacts`（title=Kiana session），或 `gh gist create --public=false`；上传完整分支 JSONL/HTML — **已核实**（本机读）。
11. `reference_project/open-swe/openswe/users/models.py`：`UserIdentity(provider, external_id)` 复合主键、`User.id` 默认 uuid7、login/email/team_id 可空、`for_session` 改名保护、`sign_in`/`_claim` 的唯一键串行化 — **已核实**（本机抽查）。
12. `reference_project/open-swe/openswe/threads/principals.py`：`Principal.kind` bot/person、`of_bot` 轮换 key 仍是同一 bot、`authorize` 机器只能建 system thread、`_assert_started_it` 用 `started_by_id` 完全相等并返回 404（L164-L169）— **已核实**（本机抽查）。
13. `reference_project/open-swe/openswe/threads/summary.py`：`thread_is_private`、`thread_is_readable`（私有仅 owner/admin）、`thread_is_promptable`（只有 owner 能 prompt/approve/open shell）— **已核实**（本机抽查）。
14. `reference_project/open-swe/openswe/threads/handlers.py`：`share_thread` 仅 owner、必须 private、忙时拒绝、删除 browser 状态并 `invalidate_cached_github_token`；`continue_thread_privately` 复制到调用者新 private thread — **已核实**（本机抽查）。
15. `reference_project/mastra/mastracode/factory/src/routes/session-access.ts`：`canReadSessionResource`（owner 或 resourceId 不同）、`canViewSourceControlSession`（同 org 且非 private 或本人）、`canSwitchSessionModel`（只有 owner）、读拒绝 404 — **已核实**（本机抽查）。
16. `reference_project/mastra/mastracode/factory/src/session/credential-policy.ts`：`principal = resolveAuthenticatedCredentialTenant(requestContext)`、不信任客户端 owner/scope、`tenant = {orgId, userId, credentialScope: run|session}`、private 必须本人、撤销后 billing scope 保留而 history 不恢复 run authority — **已核实**（本机抽查）。
17. `reference_project/mastra/mastracode/factory/src/routes/source-control-sessions.ts`：`ownershipRefusal` 拒绝无 factoryProjectId/Slack/worker session、`markOwnerChange` 写 reactive signal、`abortActiveRun` 并有界等待 — **已核实**（本机抽查）。
18. `reference_project/agentscope/src/agentscope/app/access/_policy.py`：`ResourcePermission` READ/EDIT、`ResourceRef(owner_id, resource_id, permission)`、`ResourceAccessPolicyBase.list_accessible(viewer_id, kind, storage)` 只映射可见资源、不管成员/分享 — **已核实**（本机抽查）。
19. `reference_project/ag2/ag2/network/identity.py`：`Passport` 的 `agent_id` 由 hub 盖章、字段变更需 unregister/re-register 换新 id、`AuthBlock` 含 scheme/issuer/audience/key_fingerprint/claim、kind 区分 agent/human/remote_agent — **已核实**（本机抽查）。
20. `reference_project/adk-python/src/google/adk/sessions/base_session_service.py`：`create_session/get_session/list_sessions` 的 `(app_name, user_id, session_id)` 作用域；`user_id` 由调用方传入；`list_sessions` 允许 `user_id=None` 列出所有用户 — **已核实**（本机抽查）。
21. `reference_project/OpenHands/src/api/cloud/types.ts`：`CloudOrganization.is_personal`、`org_id === user_id` 注释、`CloudMyBudget` per-user/org 限额、`CloudServiceAccount.id` 作为 Automations 的 run_as user、`CloudApiKeyMetadata.org_id`/legacy key 400 — **已核实**（本机抽查）。
22. `reference_project/codex/codex-rs/login/src/token_data.rs`：`chatgpt_user_id`、`chatgpt_account_id`、`login_owner_id`（token 轮换保留）、`oauth_provenance {issuer, client_id}`、注释“never infer authority from unverified token claims” — **已核实**（本机抽查）。
23. Zanzibar: "Zanzibar: Google's Consistent, Global Authorization System", USENIX ATC 2019（relation tuple、userset、zookie、single snapshot）— **已核实**（网页抓取）。
24. OpenID Connect Core 1.0：`iss` + `sub` 为主体标识，`email` 非身份键；errata set 2 已核对 — **修正**（修正点为采用 errata set 2 的表述；核心 `iss+sub` 已核实）。
25. SCIM RFC 7643 §3.1/§3.2：`id`、`externalId`、`userName` 的稳定性与作用域 — **已核实**。
26. RFC 8693 "OAuth 2.0 Token Exchange" §1.1（impersonation vs delegation）、§4.1（`act`/`may_act`）— **已核实**（locator 已补 §1.1）。
27. "Macaroons: Cookies with Contextual Caveats for Decentralized Authorization in the Cloud", NDSS 2014：attenuation、第三方 caveat；端到端新增约 470µs 延迟 — **已核实**（延迟口径为端到端新增，不是单次校验）。
28. Progent, arXiv:2504.11703：Z3 用于策略更新时的收窄/扩张检查；每 tool call 用确定性 JSON schema；用户研究中 6% 是 policy updates 被拒（不是攻击拦截率）；审批可配置 — **修正**（修正上述口径）。
29. CaMeL, arXiv:2503.18813：plan/execution 分离；AgentDojo 上安全策略下任务完成率 77%、无防御 84%；正文有 ASR 数据，§6.4 列出已知限定 — **已核实**（数字为任务完成率，不是安全率）。
30. "Authenticated Delegation and Authorized AI Agents", arXiv:2501.09674：user ID-token、Agent-ID token、Delegation Token 的概念框架，无产品实现/评测 — **已核实**（概念论文）。
31. BeyondCorp: "BeyondCorp: A New Approach to Enterprise Security", Google, ;login: 2014：每次请求按用户+设备授权、默认拒绝 — **已核实**。
32. MCP Security Best Practices（modelcontextprotocol.io，2025-11-25 版本）：confused deputy、token passthrough、session id 不能作为认证 — **已核实**（版本已更新到 2025-11-25）。
33. MCP 生态与攻击面研究，arXiv:2503.23278：6,888 个 server 是 Table 2，7,437 个 Smithery CLI 是 Table 4；4 阶段/16 活动/4 攻击者/16 威胁 — **修正**（修正两个数字的表号与口径；因未保留可核对的标题，不写标题）。
34. Firecracker, NSDI 2020：基于 KVM 的 microVM，强隔离 — **已核实**。
35. Crosby & Wallach, "Efficient Data Structures for Tamper-Evident Logging", USENIX Security 2009：哈希链/历史树可检测篡改 — **已核实**。
36. W3C PROV-O Recommendation 2013：`wasAttributedTo`、`wasGeneratedBy`、`wasDerivedFrom`、`used` — **已核实**。
37. AgentPoison, NeurIPS 2024, arXiv:2407.12784：记忆/知识库投毒可在极低投毒比例下高成功率触发目标行为 — **已核实**（未引用具体百分比）。
38. PoisonedRAG, arXiv:2402.07867：每条目标问题注入 5 条文本，black-box 设置下约 90% 攻击成功率 — **已核实**（数字与设置已核对）。
39. Zep, arXiv:2501.13956：bi-temporal `t_valid`/`t_invalid`；论文中的 98.0 是 full-context 基线，不是 MemGPT 的分数 — **已核实**（修正常见误读）。
40. TheAgentCompany, arXiv:2412.14161：共享 workspace、17 个 NPC 同事；v3 中 Gemini-2.5-Pro 自主完成 30.3%、部分完成 39.3%、平均 27.2 步、$4.2；GPT-4o 8.6% — **已核实**（版本为 v3）。
41. "Pre-hijacked accounts: An emerging attack method...", Microsoft Security Blog, 2022：攻击者预先用受害者邮箱注册，受害者后续登录继承攻击者设置 — **已核实**。
42. nOAuth（Descope, 2023-06-20）：Azure AD 可变 `email` claim 导致 account takeover；> $75,000 赏金、数百应用、两家 provider — **已核实**。
43. GitHub Docs, "Changing your username"：改名后旧用户名可被他人认领，旧引用不会自动重定向 — **已核实**。
44. OpenAI, "March 20 ChatGPT outage: Here's what happened", 2023：Redis 客户端库缺陷导致部分用户看到他人对话标题 — **已核实**。
45. UpGuard, "Data Exposure in Microsoft Power Apps", 2021：OData 默认匿名可访问导致大量记录暴露 — **已核实**（不引用具体记录数）。
46. PromptArmor, "Slack AI: Security Analysis", 2024：通过公开频道注入使 Slack AI 泄露私有频道内容 — **已核实**。
47. LLM-as-a-judge / MT-Bench, arXiv:2306.05685：与人类偏好一致率约 80% 以上（MT-Bench 85%、Arena 87%）；“不能作高风险归属判定”是本文的工程推论，不是论文结论 — **修正（部分）**。
48. `reference_project/OpenHands/docs/SELF_HOSTING.md` L17/L57/L67：single user、`LOCAL_BACKEND_API_KEY` 保护 `/api/*`、公开模式要求 `X-Session-API-Key` — **已核实**（本机抽查）。
49. `reference_project/ClaudeCode/src/utils/sessionIngressAuth.ts` L1-L120、`src/cli/transports/SSETransport.ts` L6/L207/L575：session ingress token 从 env/FD/well-known 文件读取并注入 session transport — **已核实**（本机抽查）。
50. "Collaborative Memory: Multi-User Memory Sharing in LLM Agents with Dynamic Access Control", arXiv:2505.18279：private/shared 两层记忆、provenance、时变 user-agent-resource 权限 — **已核实**（摘要/页面）。
51. Slack API Docs, `users.info` / `team_id`：user id 在 workspace 内稳定，需与 team_id 组合；display name 可改 — **已核实**。

### 附录：未核实来源（不作为决策依据）

- **U1 GitHub numeric account id 的不可变性**：未在 GitHub 官方文档中找到明确承诺；只有 Open SWE 代码注释。**未核实**，本设计不依赖 numeric id。
- **U2 OpenHands Cloud 服务端 org/成员/预算语义**：只读到 `src/api/cloud/types.ts` 的客户端类型与注释，服务端实现未验证。**未核实**，仅作“personal org 表达方式”的参考，不作事实依据。
- **U3 多 OS 用户共享一个 daemon 的产品实现**：未找到可引用的产品。**未核实**，v1 明确不支持。
- **U4 account-link false merge / false split 的量化数据**：未找到公开统计。**未核实**，M10 只使用合成数据集，不声称真实分布。
- **U5 Work 默认可见性的实证**：没有产品数据支持“默认 private 更好”。**未核实**，D2 是 fail-closed 的设计选择，不是实证结论。
- **U6 本地单节点 ReBAC/授权求值的成本与延迟**：未找到可引用测量。**未核实**，M5 用自测门槛。
- **U7 principal 删除与不可篡改审计的实践**：未找到标准方案。**未核实**，D9 采用 tombstone + crypto-shredding 的保守组合。
- **U8 所有权转移后的预算归属规则**：未找到产品规范。**未核实**，D4 的“历史留旧 owner、新花费记新 owner”是本文定义。
- **U9 Firecracker 在 macOS/Windows 的支持**：未取官方声明；本文只按 Linux/KVM 使用。**未核实**，不作跨平台依据。
- **U10 Ollama 暴露规模**：原链接 404，未引用任何数字。**未核实**。
- **U11 NIST SP 800-63B-4**：抓取内容截断，未作为证据。**未核实**。
- **U12 TRACE 回归视图**：未取得可引用 locator。**未核实**，本文未使用。
