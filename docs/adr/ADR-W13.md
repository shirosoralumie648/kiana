# ADR-W13 独立云主 PM、组合计费与多设备 Mesh

> 当前模块归属。Mesh 客户端在 `kiana-server::mesh_client`，公共线类型归 `kiana-protocol`。D4 egress 评测实现在 `kiana-evals`。

## 状态

已决策（PRD v2.2 强制前置，实施状态见正文）。对应 PRD §9.3–9.5、§11.3、§13.1、§14.2 及独立云仓架构规格。Work 所有权、进程监管、记忆同步和审计分别遵循 [ADR-W01](ADR-W01.md)、[ADR-W07](ADR-W07.md)、[ADR-W12](ADR-W12.md) 与 [ADR-W14](ADR-W14.md)。[Master PRD v2.2](../specs/KIANA_MASTER_PRD_v2.md) · [独立云架构](../../../kiana-cloud/docs/ARCHITECTURE_AND_PRD.md)

## 背景与约束

PRD 的 `cloud/kiana-worker` 指历史部署路径，当前独立服务位于相邻仓库 `kiana-cloud/worker/`。现有 Cloudflare Worker 通过 `KianaSessionBrain` 和 `DeviceMeshHub` 提供会话、同步、设备接入与出站 Mesh，按范围传递网关密钥的路径与环境共享网关配置均存在。代码中的 Cloudflare SQLite Durable Object 类与计划中的独立 Node/SQLite 服务是不同部署形态。主仓 37 个 crate 中没有 `kiana-pm-core`，该名称在云规格中描述待抽离的纯逻辑边界。完整的 `wasm32` PM、独立 Node 宿主、每账号自动计费绑定及 EasyTier 托管接线均需实现和联调验收。 [Worker 绑定](../../../kiana-cloud/worker/wrangler.toml) · [会话路由](../../../kiana-cloud/worker/src/device_session_routes.ts) · [工作区清单](../../Cargo.toml)

## 架构决策

1. **每账号一个可写云主 PM。** Cloudflare 形态以账号级 Durable Object 持有主 PM 与协议状态，单容器形态用 Node 服务及持久卷 SQLite 提供等价的事务、重放与重启语义。两形态共用业务契约和主 PM 逻辑，单一账号只在一种部署中持有有效写入纪元。Work/会话等对象可形成独立分区，统一由账号 Owner 提交并分配单调 `seq`。Protocol v3 客户端以水位续流，快照与后续事件在同一提交水位衔接。离线本机模式用独立暂存分支，重连时经确认并带当前修订提交，避免本地形成第二个云 Owner。
2. **云 PM 编译目标为 `wasm32-unknown-unknown`。** 优先从现有领域与编译纯逻辑中形成受 `cfg` 和 feature 约束的构建面。保持 37 crate DAG 和 `kiana-core::storage` 的现有平台边界。纯模块接受结构化 Work 状态、上下文输入和设备能力投影，返回转移与派单建议。时钟、随机、外部调用、持久化和签发由对应 Worker/Node 宿主注入。两形态都以宿主的标准 WebAssembly 实例化运行，以相同 fixture 验证本地 Rust、两种云宿主的决定和编码一致。新逻辑启用前，既有 TypeScript 会话 Worker 作为迁移基线。
3. **原版 `new-api` 独立按账号计费。** 云账号经认证后绑定其专属 `new-api` User Token，以加密存储保存，查询与转发均从当前账号的绑定解析。全局转发密钥限既有受控兼容路径，已纳入独立计费的账号缺绑定时显式中止且不消耗共享余额。原版 `new-api` 处理聚合、支付、扣费、渠道限流和余额，云端按 Work 的预估区间、80% 提示、100% 体面暂停收紧预算，同时支持经明确选择的 BYOK 和本机模型。网关鉴权材料只在服务端解析，不进入模型、设备同步或审计正文。
4. **443 出站 WSS 负责控制和中继。** 设备使用 RFC 8628 配对流程建立带账号、设备、权限和有效期的绑定，再凭短期设备授权从内网向配置的服务发起 WSS。对话、审批、Work 状态与移动端走云端权威控制面，`decision_seq` 用于审批 CAS。设备派单、回执及中继数据使用已登记端点密钥的 X25519 + ChaCha20-Poly1305 信封，校验目标、有效期、关联工作标识、`aad_seq` 和动作摘要。云 PM 处理用户授权提交的对话和结构化状态，Mesh 中继仅传输端到端密文。设备沿用 `device_hello.heartbeatIntervalMs` 通告的 20 秒心跳，断线以退避和抖动重连，更新授权并从上次确认水位续传。幂等记录以 `(owner, device, task_id, attempt)` 为唯一键，在同一事务中保存并比较不可变的 `action_digest`。键与摘要相同的重试返回既有结果或运行态，同键不同摘要和旧写入纪元均拒绝。即使设备睡眠或服务重启，重复送达也不能重复触发副作用。
5. **EasyTier 是可选的本地托管侧车。** 绑定设备经本机授权才启动 `--no-tun` 用户态模式，支持 `smoltcp` 并只向受管客户端暴露最小端口转发或受限代理接口。侧车无需 root，保持系统路由表和 VPN 配置，局部使用仓库批准的对端发现和连接能力。大型 Diff、PTY 流、`WIP Patch Bundle` 和协作产物可走已认证的 P2P 数据通道。侧车缺失、关闭、超时、严格对称 NAT 或策略拒绝时，可在同一 ACL 与加密规则下使用 443 WSS 中继。启用直连需符合部署的出站策略，要求仅 443 出站的企业部署关闭直连并使用受管中继。P2P 或中继均不改变快照身份、数据接收方、权限及预算。
6. **环境快照默认留执行设备，出网采用显式授权。** 环境 Snapshot 由拥有 Run 的 `kiana-env` 或云容器执行面生成，默认记录镜像内容摘要、平台、工具链指纹、仓库版本、创建时间和过期时间。记录按 Work/Run/attempt 与环境指纹索引，云控制面接收经授权的脱敏描述及制品引用。需跨机移交时对允许的快照制品加密，校验内容 SHA-256、目标、时效与大小，按分片水位续传，应用前再核对基准和策略。源文件、未授权环境变量、Keychain、私有 CA 私钥和本机原始记忆始终留在所属信任边界。`KIANA_API_BASE_URL` 缺省时无隐式外部控制面，禁止出网的部署仅在本地保留状态、快照与审计。
7. **离线、换机及多端审批沿用同一权威记录。** 设备离线时显示唤醒队列、改派在线设备或带费用预估的云容器，由用户或托管策略确认。Auto-Park 为获准移交的未提交改动生成绑定基准的加密 `WIP Patch Bundle`，用户可选择在目标设备隔离 Worktree 校验后恢复，或远控原设备继续。审批先送当前活跃端，20 秒未响应或锁屏时升级移动端。这一时间独立于 Mesh 心跳，任一端的有效 `decision_seq` 提交成功后，其余端以同一事件取消待审展示。

## 备选方案与权衡

| 方案 | 取舍 |
| --- | --- |
| 每台设备独立运行云主 PM，再合并状态 | 可离线写入，但无法对已执行的审批或派单消除冲突。采用账号唯一 Owner，离线以显式分支合并。 |
| 自建计费或长期共享 `new-api` Token | 前者承担重复支付和账务运维，后者会混淆账单与权限。使用原版网关和独立凭据，兼容路径不得隐式替代绑定。 |
| 只用云中继或强制 TUN | 前者增加大文件中继延迟和支出，后者要求系统网络变更。保留 443 WSS，并在允许的设备上托管可停用的无 TUN 侧车。 |
| 把宿主会话或 `kiana-core::storage` 整体移植到 Worker | 会引入 OS/文件依赖和第二份运行语义。仅将无宿主依赖的决策逻辑编译成 Wasm，明确 IO 接口。 |

## 代码落位与不变量

| 位置 | 现有基线与实施责任 |
| --- | --- |
| `kiana-cloud/worker` | 延续 `durable_session.ts::KianaSessionBrain`、`mesh_hub.ts::DeviceMeshHub`、`mesh_protocol.ts::{parseEnvelope,parseTask}` 和 `device_auth_hub.ts::DeviceAuthHub` 的会话、Mesh 和鉴权边界。DO 与目标 Node/SQLite 的适配必须执行相同作用域、序列、配额、水位和去重契约。云端 `scopedGatewayFromEnv` 与 `UpstreamQuotaGateway` 是专属 Token 接线处。 [会话](../../../kiana-cloud/worker/src/durable_session.ts) · [Mesh](../../../kiana-cloud/worker/src/mesh_hub.ts) · [鉴权](../../../kiana-cloud/worker/src/device_auth_hub.ts) · [网关](../../../kiana-cloud/worker/src/upstream_gateway.ts) |
| `kiana-sdk`、`kiana-server`、`kiana-host` | 现有 `kiana-sdk::mesh::{E2eeEnvelope,E2eeReplayWindow,LocalPolicyCeiling}` 和 `kiana-sdk::gateway::UpstreamGatewayRouter` 提供 Rust 线契约。`mesh_client::run_mesh_live_session`、`mesh_client/policy.rs` 和 `kiana-host` 负责终端接入与会话调度。持久水位和可选 `MeshTransport` 数据路径在宿主适配层接入。 [SDK Mesh](../../crates/kiana-sdk/src/mesh.rs) · [Rust 接入](../../crates/kiana-server/src/mesh_client/live_loop.rs) · [本机策略](../../crates/kiana-server/src/mesh_client/policy.rs) · [Host](../../crates/kiana-host/src/runtime.rs) |
| `kiana-session`、`kiana-config`、`kiana-policy`、`kiana-sandbox` 与 `kiana-env` | 以 `work_pm_v2`、`work_context`、`work_d4::egress::EgressGate` 为纯逻辑候选及边界参考。收到 `task_dispatch` 后先认证解密并绑定请求摘要，再以目标设备 Workspace Trust、父委派额度、`kiana-policy`、`kiana-sandbox` 和出站政策重求值，之后才交给监督入口。`kiana-env` 保持零 workspace 依赖，环境契约经 `kiana-tools::remote` 通信。 [PM 逻辑](../../crates/kiana-session/src/work_pm_v2/mod.rs) · [出站门禁](../../crates/kiana-evals/src/work_d4/egress.rs) · [依赖纪律](../../ARCHITECTURE.md) |

设备认证、端到端加密和云端审批只证明消息的来源与意图。能否执行始终取决于目标设备当前策略。云端、设备和侧车的网络及密钥配置各有自己的最小权限，始终服从企业零数据出网策略。

## 兼容性与回滚

保留现有 RFC 8628、WSS、SSE、网关与旧设备协商入口，按能力协商逐步启用快照、越权拒绝细节和 P2P。关闭侧车即切回加密中继，禁止中继时明确显示不可传输。切换云端存储或 PM 实现前，封存确认水位、幂等账本、Owner epoch、批准记录、账号计费绑定与 Token 密文引用。在候选只读重放校验后对旧部署写入加栅栏，再授权新部署写入。若未提交新纪元事件可恢复原 writer。若已提交则在只读服务下恢复并重放，待新事件与幂等账本均可解释后发放更高纪元。计费和已派单执行始终先对账，避免切回造成重复扣费或执行。

## 可执行验证门禁

以下是现有的线契约和云测试入口。`npm run test:worker` 在独立云仓执行。

```bash
cargo test --locked -p kiana-sdk --test cloud_mesh_contracts
cargo test --locked -p kiana-server --test mesh_client --test mesh_live_e2e
(cd ../kiana-cloud && npm run test:worker)
```

发布门禁在两种云宿主分别执行同一版本的事件回放、Wasm 决策向量和 `REM-01` 真机路径。使用两个账号在原版网关分别确认扣费、查额度和绑定缺失的拒绝。使用两台设备及 443 仅出站防火墙，模拟网络断开超过 60 秒、重发同一派单、审批竞争及 Owner 崩溃，检查连续水位、至多一次外部副作用和本机拒绝原因。在允许 P2P 的网络中验证直连，关闭侧车或让直连失败后验证 443 加密中继，核对同一制品的目标、版本和 SHA-256。使用本地策略拒绝的动作及带敏感字段的环境快照作为负例，确认云端记录与网络观察均无明文泄漏。上述真机门禁随功能实施执行。
